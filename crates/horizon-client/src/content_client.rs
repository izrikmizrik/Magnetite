//! The client's side of `horizon:content` (docs/design/server-content-delivery.md, sections 4, 6
//! and 7): the server's offer read, the files this computer lacks asked for and put together in
//! the cache that outlives the game (`horizon-server-content`), each checked by its SHA-256.
//!
//! Stage 1 keeps what it receives; packs and models are used from stage 2, mods from stages 3
//! and 4. Until then a required WebAssembly mod is declined, and so is an offer larger than the
//! one-download limit.
use horizon_protocol::content_delivery::{Clientbound, Hash, Kind, MAX_WANT, Offer, Serverbound};
use horizon_server_content::{Download, Store};
use std::collections::HashMap;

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
}

impl Receiver {
    /// A receiver whose cache is `root`.
    pub fn at(root: std::path::PathBuf) -> Self {
        Self {
            root: Some(root),
            ..Self::default()
        }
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
