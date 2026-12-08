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
