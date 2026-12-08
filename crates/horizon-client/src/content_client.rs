//! The client's side of `horizon:content` (docs/design/server-content-delivery.md, sections 4, 6
//! and 7): the server's offer read, the files this computer lacks asked for and put together in
//! the cache that outlives the game (`horizon-server-content`), each checked by its SHA-256.
//!
//! Once everything is in, [`Receiver::received`] names the files the game uses: packs go on
//! top of the player's own and models are baked for [`models`] (stage 2), mods wait for stages
//! 3 and 4. Until then a required WebAssembly mod is declined, and so is an offer larger than the
//! one-download limit.
use horizon_protocol::content_delivery::{
    Clientbound, Hash, Item, Kind, MAX_WANT, Offer, Serverbound,
};
use horizon_server_content::{Download, Store};
use std::{collections::HashMap, path::PathBuf};

/// The most one server's offer may download before stage 3's question exists, in bytes.
pub const MAX_DOWNLOAD: u64 = 256 << 20;
/// The cache's folder in Magnetite's data folder.
pub const FOLDER: &str = "server-content";

/// One configuration's exchange.
#[derive(Default)]
pub struct Receiver {
    /// The cache's folder: [`FOLDER`] in Magnetite's data folder unless [`Receiver::at`] says.
    root: Option<std::path::PathBuf>,
    store: Option<Store>,
    /// The files asked for, by hash: their size, and their download once a piece came.
    waiting: HashMap<Hash, (u64, Option<Download>)>,
    /// What the offer named that this client takes, in the server's order.
    offered: Vec<(Kind, Hash, String)>,
    /// The cache's index name for the server: its key, or one name for unsigned servers.
    server: String,
    /// The server's address as this client joined it (for its trust record).
    address: Option<String>,
    /// The player's question, waiting to be shown ([`Receiver::take_question`]).
    question: Option<Question>,
    /// The server's WebAssembly mods this client takes, and whether they get every function
    /// (otherwise the restricted profile, docs/design/server-content-delivery.md §3.4).
    mods: Vec<(Hash, String)>,
    full_access: bool,
}

/// A file of the server's that is in the cache, ready for the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub kind: Kind,
    pub hash: Hash,
    pub path: PathBuf,
    /// The name the server gave it.
    pub name: String,
    /// The cache's folder.
    pub cache: PathBuf,
    /// The server that sent it: its key in hex (`unsigned` without one) and the address joined.
    pub server: String,
    pub address: String,
}
impl Received {
    /// A model ([`Kind::Model`]) baked for this device: read back from the cache's `baked/`
    /// folder, or baked from the file and kept there. Takes as long as baking: off the game's
    /// thread.
    pub fn baked_model(&self) -> Result<horizon_model_bake::Model, String> {
        // Models draw with the entity atlas for now: its textures stay small on every device.
        let limits = horizon_model_bake::Limits::ATLAS;
        let dir = self.cache.join("baked");
        let baked = dir.join(horizon_model_bake::baked_name(
            &horizon_server_content::hex(&self.hash),
            &limits,
        ));
        if let Ok(data) = std::fs::read(&baked)
            && let Ok(model) = horizon_model_bake::Model::decode(&data)
        {
            return Ok(model);
        }
        let source = std::fs::read(&self.path).map_err(|e| e.to_string())?;
        let model = horizon_model_bake::bake(&source, &limits).map_err(|e| e.to_string())?;
        // Written whole or not at all, as the cache's own files are.
        let tmp = dir.join(format!(".{}.tmp", std::process::id()));
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&tmp, model.encode()))
            .and_then(|()| std::fs::rename(&tmp, &baked));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            log::warn!(
                "Horizon: could not keep the baked model {:?}: {e}",
                self.name
            );
        }
        Ok(model)
    }
    /// Its hash in hex, as the cache names its file.
    pub fn hash_hex(&self) -> String {
        horizon_server_content::hex(&self.hash)
    }
    /// The id a pack goes by in the game's server packs: the hash's first 16 bytes.
    pub fn pack_id(&self) -> u128 {
        let mut id = [0; 16];
        id.copy_from_slice(&self.hash[..16]);
        u128::from_be_bytes(id)
    }
}

impl Receiver {
    /// A receiver whose cache is `root`.
    pub fn at(root: std::path::PathBuf) -> Self {
        Self {
            root: Some(root),
            ..Self::default()
        }
    }

    /// The server's files this client takes, once it has answered `Ready`: packs and models in
    /// the order the server gave. Their use is recorded in the cache's index.
    pub fn received(&self) -> Vec<Received> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let address = self
            .address
            .clone()
            .or_else(thread_server)
            .unwrap_or_default();
        let out: Vec<Received> = self
            .offered
            .iter()
            .filter(|(_, hash, _)| store.contains(hash))
            .map(|(kind, hash, name)| Received {
                kind: *kind,
                hash: *hash,
                path: store.path(hash),
                name: name.clone(),
                cache: self.root.clone().unwrap_or_default(),
                server: self.server.clone(),
                address: address.clone(),
            })
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let hashes: Vec<Hash> = out.iter().map(|r| r.hash).collect();
        if let Err(e) = store.touch(&self.server, &hashes, now) {
            log::warn!("Horizon: server content index: {e}");
        }
        out
    }

    /// The answers to one message from the server.
    pub fn handle(&mut self, data: &[u8]) -> Vec<Serverbound> {
        let declined = |reason: &str| {
            vec![Serverbound::Declined {
                reason: reason.into(),
            }]
        };
        let message = match Clientbound::decode(data) {
            Ok(message) => message,
            Err(e) => return declined(&format!("unreadable: {e}")),
        };
        match message {
            Clientbound::Offer(offer) => self.offer(offer),
            Clientbound::Chunk { hash, offset, data } => {
                let Some(store) = &self.store else {
                    return declined("a piece before the offer");
                };
                let Some((size, download)) = self.waiting.get_mut(&hash) else {
                    return declined("a piece of a file not asked for");
                };
                if download.is_none() {
                    match store.download(hash, *size) {
                        Ok(d) => *download = Some(d),
                        Err(e) => return declined(&format!("the cache: {e}")),
                    }
                }
                let d = download.as_mut().expect("made above");
                if let Err(e) = d.push(offset, &data) {
                    return declined(&e.to_string());
                }
                if d.is_complete() {
                    let (_, done) = self.waiting.remove(&hash).expect("waiting");
                    if let Err(e) = done.expect("made above").finish() {
                        return declined(&e.to_string());
                    }
                    if self.waiting.is_empty() && self.question.is_none() {
                        return self.ready();
                    }
                }
                Vec::new()
            }
            Clientbound::Refused { reason, .. } => {
                declined(&format!("the server refused a file it offered: {reason}"))
            }
        }
    }

    /// The player's question about the server's mods, once, when the offer needs one: the
    /// game shows it and sends what [`Question::answer`] gives.
    pub fn take_question(&mut self) -> Option<Question> {
        self.question.take()
    }

    /// Everything is in: the server is told, after the mods' check.
    fn ready(&mut self) -> Vec<Serverbound> {
        let root = self.root.clone().unwrap_or_default();
        ready_for(&root, &self.mods, self.full_access)
    }

    fn offer(&mut self, offer: Offer) -> Vec<Serverbound> {
        let declined = |reason: String| vec![Serverbound::Declined { reason }];
        let root = self
            .root
            .clone()
            .unwrap_or_else(|| crate::logging::data_dir().join(FOLDER));
        self.root = Some(root.clone());
        let store = match Store::open(&root) {
            Ok(store) => store,
            Err(e) => return declined(format!("the cache: {e}")),
        };
        let signed = match (offer.server_key, offer.signature) {
            (Some(key), Some(signature)) => {
                if !verify(&offer, &key, &signature) {
                    return declined("the server's list of files is not signed by its key".into());
                }
                Some(key)
            }
            _ => None,
        };
        let address = self
            .address
            .clone()
            .or_else(thread_server)
            .unwrap_or_default();
        // The server's WebAssembly mods: what the player's setting says of them.
        let mods: Vec<&Item> = offer
            .items
            .iter()
            .filter(|i| i.kind == Kind::WasmMod)
            .collect();
        let mut question = None;
        let mut taken: Vec<&Item> = Vec::new();
        if !mods.is_empty() {
            let decision = decide(&root, &address, signed, &mods);
            match decision {
                Decision::Take { full_access } => {
                    taken = mods.clone();
                    self.full_access = full_access;
                }
                Decision::Ask(q) => {
                    taken = mods.clone();
                    self.full_access = q.full_access;
                    question = Some(q);
                }
                Decision::Refuse(reason) => {
                    if mods.iter().any(|m| m.required) {
                        return declined(reason);
                    }
                    log::info!("Horizon: the server's optional mods are left out: {reason}");
                }
            }
        }
        let takes = |i: &&Item| i.kind != Kind::WasmMod || taken.iter().any(|t| t.hash == i.hash);
        let wanted: Vec<&Item> = offer
            .items
            .iter()
            .filter(takes)
            .filter(|i| !store.contains(&i.hash))
            .collect();
        let bytes: u64 = wanted.iter().map(|i| i.size).sum();
        if bytes > MAX_DOWNLOAD {
            return declined(format!(
                "the server's files are {} MB, more than this client downloads at once",
                bytes >> 20
            ));
        }
        self.waiting = wanted.iter().map(|i| (i.hash, (i.size, None))).collect();
        self.offered = offer
            .items
            .iter()
            .filter(takes)
            .map(|i| (i.kind, i.hash, i.name.clone()))
            .collect();
        self.mods = taken.iter().map(|i| (i.hash, i.name.clone())).collect();
        self.server = match offer.server_key {
            Some(key) => horizon_server_content::hex(&key),
            None => "unsigned".into(),
        };
        self.store = Some(store);
        // An empty file is whole before any piece.
        let empty: Vec<Hash> = wanted
            .iter()
            .filter(|i| i.size == 0)
            .map(|i| i.hash)
            .collect();
        for hash in empty {
            self.waiting.remove(&hash);
        }
        let hashes: Vec<Hash> = self.waiting.keys().copied().collect();
        let mut go: Vec<Serverbound> = hashes
            .chunks(MAX_WANT)
            .map(|part| Serverbound::Want(part.to_vec()))
            .collect();
        if let Some(mut q) = question {
            // Nothing is asked for until the player says yes.
            q.ready_now = go.is_empty();
            q.yes = std::mem::take(&mut go);
            q.taken = self.mods.clone();
            self.question = Some(q);
            return Vec::new();
        }
        if go.is_empty() {
            return self.ready();
        }
        go
    }
}

/// `Ready`, once the WebAssembly mods taken (in the cache at `root`) fit the restricted
/// profile; every function given, they are not checked.
fn ready_for(
    root: &std::path::Path,
    mods: &[(Hash, String)],
    full_access: bool,
) -> Vec<Serverbound> {
    if !full_access {
        let Ok(store) = Store::open(root) else {
            return vec![Serverbound::Declined {
                reason: "the cache could not be opened".into(),
            }];
        };
        for (hash, name) in mods {
            let path = store.path(hash);
            let checked = horizon_mod_package::Package::read(&path)
                .and_then(|package| package.wasm(&path))
                .and_then(|module| horizon_mod_package::server_profile::refusals(&module));
            let reason = match checked {
                Ok(refused) if refused.is_empty() => continue,
                Ok(refused) => format!(
                    "the server's mod {name} uses what a server's mod may not: {}",
                    refused.join(", ")
                ),
                Err(e) => format!("the server's mod {name}: {e}"),
            };
            return vec![Serverbound::Declined { reason }];
        }
    }
    vec![Serverbound::Ready]
}

/// Whether `signature` is `key`'s, over the offer's items.
fn verify(offer: &Offer, key: &[u8; 32], signature: &[u8; 64]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&offer.signed_bytes(), signature)
        .is_ok()
}

thread_local! {
    /// The server the network thread is joining (`net`'s session thread sets it).
    static SERVER: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}
/// Names the server this thread's connection joins, for its trust record.
pub fn set_thread_server(address: &str) {
    SERVER.with(|s| *s.borrow_mut() = Some(address.to_owned()));
}
fn thread_server() -> Option<String> {
    SERVER.with(|s| s.borrow().clone())
}

/// The player's setting «Моды от серверов» (docs/design/server-content-delivery.md §3.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerMods {
    /// A server that needs mods says which and lets nobody in.
    #[default]
    Off,
    /// Only mods published on Magnetite's mod platform, by their hash.
    Verified,
    /// Any mod, after the player agreed, in the restricted profile.
    Allow,
    /// Any mod, after the player agreed, with every function.
    AllowAll,
}
impl ServerMods {
    pub const ALL: [Self; 4] = [Self::Off, Self::Verified, Self::Allow, Self::AllowAll];
    /// Its value in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Verified => "verified",
            Self::Allow => "allow",
            Self::AllowAll => "allow_all",
        }
    }
    pub fn parse(text: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == text)
            .unwrap_or_default()
    }
}

/// The player's setting, kept in the cache folder so the launcher and the game
/// (on a PC, two processes) read the same one.
pub const SETTING_FILE: &str = "server-mods.txt";
/// Keep the player's setting.
pub fn set_server_mods(setting: ServerMods) -> std::io::Result<()> {
    let root = crate::logging::data_dir().join(FOLDER);
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join(SETTING_FILE), setting.key())
}
/// The player's setting (off until they choose).
pub fn server_mods() -> ServerMods {
    setting_at(&crate::logging::data_dir().join(FOLDER))
}
fn setting_at(root: &std::path::Path) -> ServerMods {
    std::fs::read_to_string(root.join(SETTING_FILE))
        .map(|text| ServerMods::parse(text.trim()))
        .unwrap_or_default()
}

/// The server's mods put in the cache from the mod platform, each the version whose file has the
/// mod's hash, checked as the launcher checks what it installs. A mod the platform doesn't
/// publish, took down or can't give is an error.
fn from_platform(
    store: &Store,
    index: &horizon_mod_package::index::Index,
    mods: &[&Item],
    fetch: &dyn Fn(&str, u64) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let unknown: Vec<&str> = mods
        .iter()
        .filter(|m| published(index, &m.hash).is_none())
        .map(|m| m.name.as_str())
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "the server's mods {} are not on Magnetite's mod platform",
            unknown.join(", ")
        ));
    }
    for item in mods {
        let (project, version) = published(index, &item.hash).expect("checked above");
        let path = store.path(&item.hash);
        if store.contains(&item.hash) {
            continue;
        }
        let fail = |e: String| format!("{} from the mod platform: {e}", project.name);
        let bytes = fetch(&version.file.url, version.file.size).map_err(fail)?;
        let mut download = store
            .download(item.hash, bytes.len() as u64)
            .map_err(|e| fail(e.to_string()))?;
        download.push(0, &bytes).map_err(|e| fail(e.to_string()))?;
        download.finish().map_err(|e| fail(e.to_string()))?;
        if let Err(e) = horizon_mod_package::index::check_file(index, project, version, &path) {
            let _ = std::fs::remove_file(&path);
            return Err(fail(e));
        }
    }
    Ok(())
}

/// The platform's project and version whose file is `hash`.
fn published<'a>(
    index: &'a horizon_mod_package::index::Index,
    hash: &Hash,
) -> Option<(
    &'a horizon_mod_package::index::Project,
    &'a horizon_mod_package::index::Version,
)> {
    let hex = horizon_server_content::hex(hash);
    index.projects.iter().find_map(|p| {
        p.versions
            .iter()
            .find(|v| v.file.sha256.eq_ignore_ascii_case(&hex))
            .map(|v| (p, v))
    })
}

/// What the player is asked about a server's mods.
#[derive(Debug)]
pub struct Question {
    pub address: String,
    /// The server answers with another key than the one the player approved: loud warning.
    pub key_changed: bool,
    /// Its mods: name and size.
    pub mods: Vec<(String, u64)>,
    /// The mods would get every function (the setting is «allow all»).
    pub full_access: bool,
    key: [u8; 32],
    hashes: Vec<Hash>,
    root: PathBuf,
    /// The messages a yes sends: the files to ask for.
    yes: Vec<Serverbound>,
    /// Nothing to download after a yes: the answer itself checks the mods and is `Ready`.
    ready_now: bool,
    /// The mods taken, by hash and name.
    taken: Vec<(Hash, String)>,
}
impl Question {
    /// The player's answer: what to send the server. A yes remembers the server's key and these
    /// mods, so the same mods are not asked about again.
    pub fn answer(self, yes: bool) -> Vec<Serverbound> {
        if !yes {
            return vec![Serverbound::Declined {
                reason: "the player didn't take the server's mods".into(),
            }];
        }
        if let Err(e) = trust::approve(&self.root, &self.address, &self.key, &self.hashes) {
            log::warn!("Horizon: could not remember the server's mods: {e}");
        }
        let mut out = self.yes;
        if self.ready_now {
            out.extend(ready_for(&self.root, &self.taken, self.full_access));
        }
        out
    }
}

/// A [`Question`] on its way to the player, with how the answer reaches the server.
pub struct Ask {
    pub question: Question,
    reply: Box<dyn FnOnce(Vec<Serverbound>) + Send>,
}
impl Ask {
    pub fn new(question: Question, reply: Box<dyn FnOnce(Vec<Serverbound>) + Send>) -> Self {
        Self { question, reply }
    }
    /// The player answered: the server is told at once.
    pub fn answer(self, yes: bool) {
        (self.reply)(self.question.answer(yes));
    }
}
impl std::fmt::Debug for Ask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.question.fmt(f)
    }
}

enum Decision {
    Take { full_access: bool },
    Ask(Question),
    Refuse(String),
}

fn decide(
    root: &std::path::Path,
    address: &str,
    key: Option<[u8; 32]>,
    mods: &[&Item],
) -> Decision {
    let names = || {
        mods.iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let setting = setting_at(root);
    match setting {
        ServerMods::Off => {
            return Decision::Refuse(format!(
                "the server needs mods ({}); mods from servers are off in the launcher",
                names()
            ));
        }
        ServerMods::Verified => {
            // Taken from the mod platform, not the server: the platform's hash, takedowns and
            // signature are what vouch for them.
            let home = crate::logging::game_home();
            let taken = Store::open(root)
                .map_err(|e| e.to_string())
                .and_then(|store| {
                    let index =
                        crate::mod_registry::load_index(&home, &crate::mod_registry::location())?;
                    from_platform(&store, &index, mods, &crate::mod_registry::download)
                });
            return match taken {
                Ok(()) => Decision::Take { full_access: false },
                Err(e) => Decision::Refuse(e),
            };
        }
        ServerMods::Allow | ServerMods::AllowAll => {}
    }
    let full_access = setting == ServerMods::AllowAll;
    let Some(key) = key else {
        return Decision::Refuse("the server doesn't sign its mods".into());
    };
    let known = trust::get(root, address);
    let key_changed = known
        .as_ref()
        .is_some_and(|k| k.key != horizon_server_content::hex(&key));
    let hashes: Vec<Hash> = mods.iter().map(|m| m.hash).collect();
    if let Some(known) = &known
        && !key_changed
        && hashes
            .iter()
            .all(|h| known.mods.contains(&horizon_server_content::hex(h)))
    {
        return Decision::Take { full_access };
    }
    Decision::Ask(Question {
        address: address.to_owned(),
        key_changed,
        mods: mods.iter().map(|m| (m.name.clone(), m.size)).collect(),
        full_access,
        key,
        hashes,
        root: root.to_owned(),
        yes: Vec::new(),
        ready_now: false,
        taken: Vec::new(),
    })
}

/// The servers whose mods the player approved: each one's key, and the mods' hashes
/// (`trust.json` in the cache, trust on first use, docs/design/server-content-delivery.md §3.3).
pub mod trust {
    use horizon_protocol::content_delivery::Hash;
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };

    pub const FILE: &str = "trust.json";

    #[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct Trusted {
        /// The server's public key, hex.
        pub key: String,
        /// The approved mods' hashes, hex.
        pub mods: BTreeSet<String>,
    }

    fn read(root: &Path) -> BTreeMap<String, Trusted> {
        std::fs::read_to_string(root.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
    fn write(root: &Path, all: &BTreeMap<String, Trusted>) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        let tmp = root.join(format!(".{FILE}.{}", std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(all).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, root.join(FILE))
    }

    /// What the player approved for `address`.
    pub fn get(root: &Path, address: &str) -> Option<Trusted> {
        read(root).remove(address)
    }
    /// Every server the player trusts.
    pub fn all(root: &Path) -> BTreeMap<String, Trusted> {
        read(root)
    }
    /// The player approved `hashes` from `address` signed by `key`: a new key replaces what was
    /// approved under the old one.
    pub fn approve(
        root: &Path,
        address: &str,
        key: &[u8; 32],
        hashes: &[Hash],
    ) -> std::io::Result<()> {
        let mut all = read(root);
        let key = horizon_server_content::hex(key);
        let entry = all.entry(address.to_owned()).or_default();
        if entry.key != key {
            *entry = Trusted {
                key,
                mods: BTreeSet::new(),
            };
        }
        entry
            .mods
            .extend(hashes.iter().map(horizon_server_content::hex));
        write(root, &all)
    }
    /// «Забыть доверие»: the server's mods are asked about again.
    pub fn forget(root: &Path, address: &str) -> std::io::Result<()> {
        let mut all = read(root);
        if all.remove(address).is_some() {
            write(root, &all)?;
        }
        Ok(())
    }
}

/// The models of the server this client is on, baked, by the name the server gave each, and
/// the pack that puts their textures in the entity atlas (`horizon_server:entity/...`).
pub mod models {
    use horizon_model_bake::Model;
    use std::{
        collections::HashMap,
        io::Write,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
    };

    /// The most texels of all a server's model textures the atlas packs: a quarter of the
    /// entity atlas's budget for packs' own models. Past it a texture is left out and its
    /// material draws in its colour.
    pub const TEXELS: u64 = 4096 * 512;
    /// The namespace the textures have in the atlas.
    pub const NAMESPACE: &str = "horizon_server";

    /// A server's model ready to draw.
    pub struct ServerModel {
        pub model: Model,
        /// Each of [`Model::textures`]' atlas sprite, unless the budget left it out.
        pub sprites: Vec<Option<String>>,
    }

    /// A model the server put on an entity (`horizon:model_entity`).
    #[derive(Clone, Debug)]
    pub struct Attached {
        pub shown: horizon_protocol::model_entity::Shown,
        /// When its animation started.
        pub since: std::time::Instant,
    }
    impl Attached {
        /// Seconds into its animation; held at the end when it does not loop.
        pub fn seconds(&self, model: &Model) -> (Option<usize>, f32) {
            let animation = self
                .shown
                .animation
                .as_deref()
                .and_then(|a| model.animation(a));
            let mut t = self.since.elapsed().as_secs_f32();
            if !self.shown.looped
                && let Some(a) = animation.and_then(|i| model.animations.get(i))
            {
                // Just short of the end, where the loop would start again.
                t = t.min(a.duration * 0.9999);
            }
            (animation, t)
        }
    }

    #[derive(Default)]
    struct State {
        attached: HashMap<u32, Attached>,
        models: HashMap<String, Arc<ServerModel>>,
        /// The textures' pack, waiting for the game to load it.
        pack: Option<(u128, PathBuf)>,
    }
    static STATE: Mutex<Option<State>> = Mutex::new(None);
    /// Bumped at every clear, so a bake that outlives its server is dropped.
    static SESSION: AtomicU64 = AtomicU64::new(0);

    /// A model by its name.
    pub fn get(name: &str) -> Option<Arc<ServerModel>> {
        STATE.lock().unwrap().as_ref()?.models.get(name).cloned()
    }
    /// How many models there are.
    pub fn count() -> usize {
        STATE.lock().unwrap().as_ref().map_or(0, |s| s.models.len())
    }
    /// The pack of the models' textures, once, when it is made: the game loads it with the
    /// server's own packs.
    pub fn take_pack() -> Option<(u128, PathBuf)> {
        STATE.lock().unwrap().as_mut()?.pack.take()
    }
    /// What the server says about an entity's model. The model need not be baked yet.
    pub fn apply(message: horizon_protocol::model_entity::Message) {
        use horizon_protocol::model_entity::Message;
        let mut state = STATE.lock().unwrap();
        let attached = &mut state.get_or_insert_default().attached;
        let since = std::time::Instant::now();
        match message {
            Message::Show(shown) => {
                attached.insert(shown.entity as u32, Attached { shown, since });
            }
            Message::Hide(entity) => {
                attached.remove(&(entity as u32));
            }
            Message::Animate {
                entity,
                animation,
                looped,
            } => {
                if let Some(a) = attached.get_mut(&(entity as u32)) {
                    a.shown.animation = animation;
                    a.shown.looped = looped;
                    a.since = since;
                }
            }
        }
    }
    /// The model on entity `id` and how it sits, once the model is baked.
    pub fn on_entity(id: u32) -> Option<(Arc<ServerModel>, Attached)> {
        let state = STATE.lock().unwrap();
        let state = state.as_ref()?;
        let attached = state.attached.get(&id)?;
        Some((
            state.models.get(&attached.shown.model)?.clone(),
            attached.clone(),
        ))
    }
    /// Whether any entity has a model: the renderer asks nothing per mob otherwise.
    pub fn any_attached() -> bool {
        STATE
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| !s.attached.is_empty())
    }
    /// The entity is gone.
    pub fn forget(id: u32) {
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            state.attached.remove(&id);
        }
    }

    /// The server is gone: so are its models.
    pub fn clear() {
        SESSION.fetch_add(1, Ordering::SeqCst);
        *STATE.lock().unwrap() = None;
    }

    /// The atlas sprite of a model's `texture`.
    pub fn sprite(hash: &[u8; 32], texture: usize) -> String {
        format!(
            "{NAMESPACE}:entity/{}/{texture}",
            &horizon_server_content::hex(hash)[..16]
        )
    }

    /// Bakes `files`' models on a thread of their own; once all are baked, they are there
    /// and their textures' pack waits for [`take_pack`].
    pub fn bake(files: Vec<super::Received>) {
        let models: Vec<_> = files
            .into_iter()
            .filter(|f| f.kind == horizon_protocol::content_delivery::Kind::Model)
            .collect();
        if models.is_empty() {
            return;
        }
        let session = SESSION.load(Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("server-models".into())
            .spawn(move || {
                let mut baked = Vec::new();
                for file in &models {
                    let started = std::time::Instant::now();
                    match file.baked_model() {
                        Ok(model) => {
                            log::info!(
                                "Horizon: the server's model {:?}: {} triangles, {} bones, {} animations ({:?})",
                                file.name,
                                model.triangles(),
                                model.bones.len(),
                                model.animations.len(),
                                started.elapsed()
                            );
                            baked.push((file, model));
                        }
                        Err(e) => log::warn!("Horizon: the server's model {:?}: {e}", file.name),
                    }
                }
                let Some(cache) = models.first().map(|f| f.cache.join("baked")) else {
                    return;
                };
                let mut texels = 0u64;
                let mut entries = HashMap::new();
                let mut textures = Vec::new();
                for (file, model) in baked {
                    let mut sprites = Vec::new();
                    for (i, t) in model.textures.iter().enumerate() {
                        texels += u64::from(t.width) * u64::from(t.height);
                        if texels > TEXELS {
                            log::warn!(
                                "Horizon: the server's model {:?}: a texture past the atlas budget",
                                file.name
                            );
                            sprites.push(None);
                            continue;
                        }
                        let name = sprite(&file.hash, i);
                        textures.push((name.clone(), t.clone()));
                        sprites.push(Some(name));
                    }
                    entries.insert(file.name.clone(), Arc::new(ServerModel { model, sprites }));
                }
                let pack = if textures.is_empty() {
                    None
                } else {
                    match write_pack(&cache, &textures) {
                        Ok(pack) => Some(pack),
                        Err(e) => {
                            log::warn!("Horizon: the server's model textures: {e}");
                            None
                        }
                    }
                };
                let mut state = STATE.lock().unwrap();
                if SESSION.load(Ordering::SeqCst) != session {
                    return;
                }
                let state = state.get_or_insert_default();
                state.models.extend(entries);
                state.pack = pack;
            });
        if let Err(e) = spawned {
            log::warn!("Horizon: could not bake the server's models: {e}");
        }
    }

    /// A resource pack of `textures` (sprite name, pixels) in `dir`, named after its contents;
    /// its id for the game's server packs, and its path.
    fn write_pack(
        dir: &Path,
        textures: &[(String, horizon_model_bake::Texture)],
    ) -> std::io::Result<(u128, PathBuf)> {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for (name, _) in textures {
            digest.update(name.as_bytes());
            digest.update([0]);
        }
        let digest: [u8; 32] = digest.finalize().into();
        let path = dir.join(format!(
            "models-{}.zip",
            &horizon_server_content::hex(&digest)[..16]
        ));
        let id = u128::from_be_bytes(digest[..16].try_into().expect("16 bytes"));
        if path.is_file() {
            return Ok((id, path));
        }
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".models-{}.tmp", std::process::id()));
        let written = (|| -> std::io::Result<()> {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
            let options = zip::write::SimpleFileOptions::default();
            let error = |e: zip::result::ZipError| std::io::Error::other(e.to_string());
            zip.start_file("pack.mcmeta", options).map_err(error)?;
            let (major, minor) = horizon_core::version::RESOURCE_PACK_FORMAT;
            write!(
                zip,
                r#"{{"pack":{{"description":"Server models","min_format":[{major},{minor}],"max_format":[{major},{minor}]}}}}"#
            )?;
            for (name, texture) in textures {
                let (namespace, relative) = name.split_once(':').expect("namespaced");
                zip.start_file(
                    format!("assets/{namespace}/textures/{relative}.png"),
                    options,
                )
                .map_err(error)?;
                let mut png = Vec::new();
                let mut encoder = png::Encoder::new(&mut png, texture.width, texture.height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .and_then(|mut w| w.write_image_data(&texture.rgba))
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                zip.write_all(&png)?;
            }
            zip.finish().map_err(error)?;
            Ok(())
        })();
        match written.and_then(|()| std::fs::rename(&tmp, &path)) {
            Ok(()) => Ok((id, path)),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_textures_pack_reads_as_a_pack() {
            let dir =
                std::env::temp_dir().join(format!("horizon-models-pack-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let texture = horizon_model_bake::Texture {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
            };
            let name = super::sprite(&[7; 32], 0);
            assert_eq!(name, "horizon_server:entity/0707070707070707/0");
            let (id, path) = super::write_pack(&dir, &[(name, texture)]).unwrap();
            let pack = crate::packs::server_pack(id, &path).unwrap();
            assert!(pack.compatible);
            let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
            assert!(
                archive
                    .by_name("assets/horizon_server/textures/entity/0707070707070707/0.png")
                    .is_ok()
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A platform index with one mod whose file is `bytes`, maybe taken down.
    fn index(bytes: &[u8], revoked: bool) -> horizon_mod_package::index::Index {
        let sha = horizon_mod_package::index::sha256(bytes);
        let project = serde_json::json!({
            "id": "wings", "kind": "mod", "name": "Wings", "summary": "Wings",
            "license": "MIT", "source": "https://github.com/someone/wings",
            "versions": [{ "version": "1.0", "api": "0.2", "game": crate::mod_registry::GAME,
                "side": "both", "capabilities": ["registries"],
                "file": { "name": "wings-1.0.hmod", "url": "https://example.org/wings.hmod",
                    "size": bytes.len(), "sha256": sha } }]
        });
        let revoked = match revoked {
            true => serde_json::json!([{ "id": "wings", "reason": "malware" }]),
            false => serde_json::json!([]),
        };
        let text = serde_json::json!({ "schema": 1, "projects": [project], "revoked": revoked })
            .to_string();
        horizon_mod_package::index::Index::parse_local(&text).unwrap()
    }

    fn item(bytes: &[u8]) -> Item {
        Item {
            hash: horizon_server_content::sha256(bytes),
            size: bytes.len() as u64,
            kind: Kind::WasmMod,
            name: "wings-1.0.hmod".into(),
            required: true,
        }
    }

    #[test]
    fn published_mods_come_from_the_platform_and_others_are_refused() {
        let root = std::env::temp_dir().join(format!("horizon-platform-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::open(&root).unwrap();
        let bytes = horizon_mod_package::Package::write_files(
            "id = \"wings\"\nname = \"Wings\"\nversion = \"1.0\"\napi = \"0.2\"\nside = \"both\"\ncapabilities = [\"registries\"]\n",
            &[],
        )
        .unwrap();
        let wings = item(&bytes);
        let fetched = std::cell::Cell::new(0);
        let fetch = |url: &str, max: u64| {
            assert_eq!(url, "https://example.org/wings.hmod");
            assert_eq!(max, bytes.len() as u64);
            fetched.set(fetched.get() + 1);
            Ok(bytes.clone())
        };
        from_platform(&store, &index(&bytes, false), &[&wings], &fetch).unwrap();
        assert_eq!(std::fs::read(store.path(&wings.hash)).unwrap(), bytes);
        // In the cache: not fetched again.
        from_platform(&store, &index(&bytes, false), &[&wings], &fetch).unwrap();
        assert_eq!(fetched.get(), 1);
        // A mod the platform doesn't list, and one it took down.
        let other = item(b"a server's own build");
        let why = from_platform(&store, &index(&bytes, false), &[&other], &fetch).unwrap_err();
        assert!(why.contains("not on Magnetite's mod platform"), "{why}");
        let fresh = Store::open(root.join("again")).unwrap();
        let why = from_platform(&fresh, &index(&bytes, true), &[&wings], &fetch).unwrap_err();
        assert!(why.contains("taken down"), "{why}");
        assert!(!fresh.contains(&wings.hash));
        // The platform gives other bytes than it lists: nothing is kept.
        let lying = |_: &str, _: u64| Ok(b"something else entirely".to_vec());
        assert!(from_platform(&fresh, &index(&bytes, false), &[&wings], &lying).is_err());
        assert!(!fresh.contains(&wings.hash));
        let _ = std::fs::remove_dir_all(&root);
    }
}
