//! The client's side of `horizon:content` (docs/design/server-content-delivery.md, sections 4, 6
//! and 7): the server's offer read, the files this computer lacks asked for and put together in
//! the cache that outlives the game (`horizon-server-content`), each checked by its SHA-256.
//!
//! Once everything is in, [`Receiver::received`] names the files the game uses: packs go on
//! top of the player's own and models are baked for [`models`] (stage 2), mods wait for stages
//! 3 and 4. Until then a required WebAssembly mod is declined, and so is an offer larger than the
//! one-download limit.
use horizon_protocol::content_delivery::{Clientbound, Hash, Kind, MAX_WANT, Offer, Serverbound};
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
}
impl Received {
    /// A model ([`Kind::Model`]) baked for this device: read back from the cache's `baked/`
    /// folder, or baked from the file and kept there. Takes as long as baking: off the game's
    /// thread.
    pub fn baked_model(&self) -> Result<horizon_model_bake::Model, String> {
        let limits = if cfg!(any(target_os = "android", target_os = "ios")) {
            horizon_model_bake::Limits::PHONE
        } else {
            horizon_model_bake::Limits::PC
        };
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
                    if self.waiting.is_empty() {
                        return vec![Serverbound::Ready];
                    }
                }
                Vec::new()
            }
            Clientbound::Refused { reason, .. } => {
                declined(&format!("the server refused a file it offered: {reason}"))
            }
        }
    }

    fn offer(&mut self, offer: Offer) -> Vec<Serverbound> {
        let declined = |reason: String| vec![Serverbound::Declined { reason }];
        if offer
            .items
            .iter()
            .any(|i| i.required && i.kind == Kind::WasmMod)
        {
            return declined(
                "this Magnetite doesn't take WebAssembly mods from servers yet".into(),
            );
        }
        let root = self
            .root
            .clone()
            .unwrap_or_else(|| crate::logging::data_dir().join(FOLDER));
        self.root = Some(root.clone());
        let store = match Store::open(root) {
            Ok(store) => store,
            Err(e) => return declined(format!("the cache: {e}")),
        };
        let wanted: Vec<_> = offer
            .items
            .iter()
            .filter(|i| i.kind != Kind::WasmMod && !store.contains(&i.hash))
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
            .filter(|i| i.kind != Kind::WasmMod)
            .map(|i| (i.kind, i.hash, i.name.clone()))
            .collect();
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
        if self.waiting.is_empty() {
            return vec![Serverbound::Ready];
        }
        let hashes: Vec<Hash> = self.waiting.keys().copied().collect();
        hashes
            .chunks(MAX_WANT)
            .map(|part| Serverbound::Want(part.to_vec()))
            .collect()
    }
}

/// The models of the server this client is on, baked, by the name the server gave each.
pub mod models {
    use horizon_model_bake::Model;
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
    };

    static MODELS: Mutex<Option<HashMap<String, Arc<Model>>>> = Mutex::new(None);
    /// Bumped at every clear, so a bake that outlives its server is dropped.
    static SESSION: AtomicU64 = AtomicU64::new(0);

    /// A model by its name.
    pub fn get(name: &str) -> Option<Arc<Model>> {
        MODELS.lock().unwrap().as_ref()?.get(name).cloned()
    }
    /// How many models there are.
    pub fn count() -> usize {
        MODELS.lock().unwrap().as_ref().map_or(0, HashMap::len)
    }
    /// The server is gone: so are its models.
    pub fn clear() {
        SESSION.fetch_add(1, Ordering::SeqCst);
        *MODELS.lock().unwrap() = None;
    }
    /// Bakes `files`' models on a thread of their own; each is there once baked.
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
                for file in models {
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
                            let mut all = MODELS.lock().unwrap();
                            if SESSION.load(Ordering::SeqCst) != session {
                                return;
                            }
                            all.get_or_insert_default().insert(file.name, Arc::new(model));
                        }
                        Err(e) => log::warn!("Horizon: the server's model {:?}: {e}", file.name),
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("Horizon: could not bake the server's models: {e}");
        }
    }
}
