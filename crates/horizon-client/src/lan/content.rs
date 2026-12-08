//! What a server sends its Horizon clients over `horizon:content` (docs/design/server-content-delivery.md,
//! sections 4 and 7): the files in its folder's `horizon-content/`, offered in the configuration
//! phase, each sent in pieces the client asked for.
//!
//! - `.zip`: a resource pack; `.glb`: a model; `.hmod`: a content or WebAssembly mod (native and
//!   Lua mods, and server-side mods, are never sent).
//! - Everything offered is required: a client that declines is turned away with its reason.
use horizon_protocol::content_delivery::{
    Clientbound, Hash, Item, Kind, MAX_CHUNK, MAX_FILE, MAX_ITEMS, MAX_TEXT, Offer, Serverbound,
    StatusSummary,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The server folder's folder of files it sends.
pub const FOLDER: &str = "horizon-content";

/// The server's signing key beside it: made at the first start, kept for good. Clients that
/// approved this server's mods remember its public half (docs/design/server-content-delivery.md
/// §3.3).
pub const KEY_FILE: &str = "server-content.key";

/// The key in `path` (PKCS#8), made and written there when there is none.
pub fn server_key(path: &Path) -> std::io::Result<ring::signature::Ed25519KeyPair> {
    use ring::signature::Ed25519KeyPair;
    let invalid = |e: &dyn std::fmt::Display| std::io::Error::other(e.to_string());
    match std::fs::read(path) {
        Ok(pkcs8) => Ed25519KeyPair::from_pkcs8(&pkcs8).map_err(|e| invalid(&e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let rng = ring::rand::SystemRandom::new();
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|e| invalid(&e))?;
            let tmp = path.with_extension("key.tmp");
            std::fs::write(&tmp, pkcs8.as_ref())?;
            std::fs::rename(&tmp, path)?;
            log::info!("Horizon: made the server's content key {}", path.display());
            Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|e| invalid(&e))
        }
        Err(e) => Err(e),
    }
}

/// The files a server offers, with where each one is.
#[derive(Debug)]
pub struct Catalog {
    pub offer: Offer,
    files: HashMap<Hash, PathBuf>,
}

impl Catalog {
    /// The files in `dir`, by name; `None` when there is no such folder or nothing to send in it.
    pub fn scan(dir: &Path) -> Option<Self> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        let mut items = Vec::new();
        let mut files = HashMap::new();
        for path in paths {
            if items.len() == MAX_ITEMS {
                log::warn!(
                    "Horizon: {} holds more than {MAX_ITEMS} files to send: the rest are left out",
                    dir.display()
                );
                break;
            }
            let Some(kind) = kind_of(&path) else {
                continue;
            };
            let size = match std::fs::metadata(&path) {
                Ok(meta) if meta.len() <= MAX_FILE => meta.len(),
                Ok(_) => {
                    log::warn!("Horizon: {} is too large to send", path.display());
                    continue;
                }
                Err(e) => {
                    log::warn!("Horizon: {}: {e}", path.display());
                    continue;
                }
            };
            let hash = match hash_file(&path) {
                Ok(hash) => hash,
                Err(e) => {
                    log::warn!("Horizon: {}: {e}", path.display());
                    continue;
                }
            };
            if files.contains_key(&hash) {
                continue;
            }
            let name: String = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .chars()
                .take(MAX_TEXT)
                .collect();
            items.push(Item {
                hash,
                size,
                kind,
                name,
                required: true,
            });
            files.insert(hash, path);
        }
        if items.is_empty() {
            return None;
        }
        log::info!(
            "Horizon: sending {} files from {} to Horizon clients",
            items.len(),
            dir.display()
        );
        Some(Self {
            offer: Offer {
                server_key: None,
                items,
                signature: None,
            },
            files,
        })
    }

    /// Signs the offer with the server's key: clients check it, and remember the key.
    pub fn sign(&mut self, key: &ring::signature::Ed25519KeyPair) {
        use ring::signature::KeyPair;
        let mut public = [0; 32];
        public.copy_from_slice(key.public_key().as_ref());
        self.offer.server_key = Some(public);
        let mut signature = [0; 64];
        signature.copy_from_slice(key.sign(&self.offer.signed_bytes()).as_ref());
        self.offer.signature = Some(signature);
    }

    /// The status answer's `horizon` field.
    pub fn summary(&self) -> StatusSummary {
        StatusSummary::of(&self.offer)
    }

    /// Answers one client message: the pieces of the files it wants (each through `send`, so a
    /// file is never in memory whole), or how the exchange ended.
    pub fn answer(
        &self,
        message: Serverbound,
        send: &mut dyn FnMut(Clientbound) -> std::io::Result<()>,
    ) -> std::io::Result<Exchange> {
        match message {
            Serverbound::Want(hashes) => {
                for hash in hashes {
                    match self.files.get(&hash) {
                        Some(path) => send_file(&hash, path, send)?,
                        None => send(Clientbound::Refused {
                            hash,
                            reason: "not offered".into(),
                        })?,
                    }
                }
                Ok(Exchange::Going)
            }
            Serverbound::Ready => Ok(Exchange::Ready),
            Serverbound::Declined { reason } => Ok(Exchange::Declined(reason)),
        }
    }
}

/// Where an exchange stands after a client message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exchange {
    /// More is coming.
    Going,
    /// The client has what it needs: configuration goes on.
    Ready,
    /// The client said no, with its reason.
    Declined(String),
}

/// What a file in the folder is sent as, by its name and, for a mod, its manifest.
fn kind_of(path: &Path) -> Option<Kind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "zip" => Some(Kind::Pack),
        "glb" => Some(Kind::Model),
        "hmod" => {
            let package = match horizon_mod_package::Package::read(path) {
                Ok(package) => package,
                Err(e) => {
                    log::warn!("Horizon: {} is not sent: {e}", path.display());
                    return None;
                }
            };
            let m = &package.manifest;
            if package.is_native() || m.lua.is_some() || format!("{:?}", m.side) == "Server" {
                log::info!(
                    "Horizon: {} stays on the server (native, Lua or server-side)",
                    path.display()
                );
                return None;
            }
            Some(if m.wasm.is_some() {
                Kind::WasmMod
            } else {
                Kind::ContentMod
            })
        }
        _ => None,
    }
}

fn hash_file(path: &Path) -> std::io::Result<Hash> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(hash.finalize().into())
}

fn send_file(
    hash: &Hash,
    path: &Path,
    send: &mut dyn FnMut(Clientbound) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut offset = 0u64;
    loop {
        let mut data = Vec::with_capacity(MAX_CHUNK);
        (&mut file).take(MAX_CHUNK as u64).read_to_end(&mut data)?;
        if data.is_empty() {
            return Ok(());
        }
        let n = data.len() as u64;
        send(Clientbound::Chunk {
            hash: *hash,
            offset,
            data,
        })?;
        offset += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_offers_its_packs_and_models_and_sends_them_in_pieces() {
        let dir = std::env::temp_dir().join(format!("horizon-content-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = vec![7u8; MAX_CHUNK + 10];
        std::fs::write(dir.join("pack.zip"), &big).unwrap();
        std::fs::write(dir.join("car.glb"), b"glTF").unwrap();
        std::fs::write(dir.join("notes.txt"), b"skip").unwrap();
        let catalog = Catalog::scan(&dir).unwrap();
        let kinds: Vec<_> = catalog
            .offer
            .items
            .iter()
            .map(|i| (i.name.as_str(), i.kind))
            .collect();
        assert_eq!(kinds, [("car.glb", Kind::Model), ("pack.zip", Kind::Pack)]);
        assert_eq!(catalog.summary().download, big.len() as u64 + 4);
        let pack = catalog.offer.items[1].hash;
        let mut sent = Vec::new();
        let step = catalog
            .answer(Serverbound::Want(vec![pack, [0; 32]]), &mut |m| {
                sent.push(m);
                Ok(())
            })
            .unwrap();
        assert_eq!(step, Exchange::Going);
        assert!(
            matches!(&sent[0], Clientbound::Chunk { offset: 0, data, .. } if data.len() == MAX_CHUNK)
        );
        assert!(
            matches!(&sent[1], Clientbound::Chunk { offset, data, .. } if *offset == MAX_CHUNK as u64 && data.len() == 10)
        );
        assert!(matches!(&sent[2], Clientbound::Refused { .. }));
        assert_eq!(sent.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_folder_offers_nothing() {
        assert!(Catalog::scan(Path::new("/no/such/folder")).is_none());
    }

    #[test]
    fn a_client_gets_what_it_lacks_and_is_ready() {
        let root = std::env::temp_dir().join(format!("horizon-content-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("server");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes: Vec<u8> = (0..MAX_CHUNK * 2 + 77).map(|i| i as u8).collect();
        std::fs::write(dir.join("pack.zip"), &bytes).unwrap();
        let catalog = Catalog::scan(&dir).unwrap();
        let mut client = crate::content_client::Receiver::at(root.join("cache"));
        let mut to_server = client.handle(&Clientbound::Offer(catalog.offer.clone()).encode());
        let mut ready = false;
        while let Some(message) = to_server.pop() {
            let message = Serverbound::decode(&message.encode()).unwrap();
            let mut to_client = Vec::new();
            match catalog
                .answer(message, &mut |m| {
                    to_client.push(m.encode());
                    Ok(())
                })
                .unwrap()
            {
                Exchange::Ready => ready = true,
                Exchange::Declined(why) => panic!("declined: {why}"),
                Exchange::Going => {}
            }
            for data in to_client {
                to_server.extend(client.handle(&data));
            }
        }
        assert!(ready);
        let store = horizon_server_content::Store::open(root.join("cache")).unwrap();
        let hash = catalog.offer.items[0].hash;
        assert_eq!(std::fs::read(store.path(&hash)).unwrap(), bytes);
        let received = client.received();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].kind, Kind::Pack);
        assert_eq!(received[0].path, store.path(&hash));
        assert_eq!(store.usage().unwrap()[0].files, 1);
        // The next time, nothing is asked for.
        let mut again = crate::content_client::Receiver::at(root.join("cache"));
        assert_eq!(
            again.handle(&Clientbound::Offer(catalog.offer.clone()).encode()),
            vec![Serverbound::Ready]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A WebAssembly `.hmod` whose module calls the host's `calls`.
    fn wasm_mod(id: &str, calls: &[&str]) -> Vec<u8> {
        let imports: String = calls
            .iter()
            .map(|c| format!("(import \"horizon\" \"{c}\" (func))"))
            .collect();
        let module = wat::parse_str(format!(
            r#"(module {imports} (@custom "dylink.0" "\01\04\00\00\00\00")
                (func (export "horizon_layout")) (func (export "horizon_in")) (func (export "horizon_hook")))"#
        ))
        .unwrap();
        let manifest = format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\
             capabilities = [\"registries\"]\n[wasm]\nsha512 = \"{}\"\ntoolchain = \"1.99.1\"\nbuilt_with = \"test\"\n",
            horizon_mod_package::manifest::sha512_of(&module)
        );
        horizon_mod_package::Package::write_files(&manifest, &[("mod.wasm", &module)]).unwrap()
    }

    /// A server folder with `files`, its catalog signed by a key of `seed`, and a client cache
    /// whose server mods setting is `setting`.
    fn server_with(
        name: &str,
        files: &[(&str, Vec<u8>)],
        seed: u8,
        setting: &str,
    ) -> (PathBuf, Catalog) {
        let root = std::env::temp_dir().join(format!("horizon-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("server");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("cache")).unwrap();
        std::fs::write(
            root.join("cache").join(crate::content_client::SETTING_FILE),
            setting,
        )
        .unwrap();
        for (file, bytes) in files {
            std::fs::write(dir.join(file), bytes).unwrap();
        }
        let mut catalog = Catalog::scan(&dir).unwrap();
        catalog.sign(&ring::signature::Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap());
        (root, catalog)
    }

    /// How an exchange ends: `Ok` when the client is ready, else the reason it declined. A
    /// question for the player is answered `answer`, and counted.
    fn exchange(
        catalog: &Catalog,
        client: &mut crate::content_client::Receiver,
        answer: bool,
        asked: &mut Vec<(bool, bool)>,
    ) -> Result<(), String> {
        let mut to_server = client.handle(&Clientbound::Offer(catalog.offer.clone()).encode());
        loop {
            if to_server.is_empty()
                && let Some(question) = client.take_question()
            {
                let (key_changed, full_access) = (question.key_changed, question.full_access);
                to_server = question.answer(answer);
                asked.push((key_changed, full_access));
            }
            let Some(message) = to_server.pop() else {
                return Err("the client stopped answering".into());
            };
            let message = Serverbound::decode(&message.encode()).unwrap();
            let mut to_client = Vec::new();
            match catalog
                .answer(message, &mut |m| {
                    to_client.push(m.encode());
                    Ok(())
                })
                .unwrap()
            {
                Exchange::Ready => return Ok(()),
                Exchange::Declined(why) => return Err(why),
                Exchange::Going => {}
            }
            for data in to_client {
                to_server.extend(client.handle(&data));
            }
        }
    }

    #[test]
    fn a_tampered_offer_is_declined() {
        let (root, mut catalog) = server_with("tampered", &[("a.zip", vec![1, 2, 3])], 1, "allow");
        catalog.offer.items[0].name = "b.zip".into();
        let mut client = crate::content_client::Receiver::at(root.join("cache"));
        let why = exchange(&catalog, &mut client, true, &mut Vec::new()).unwrap_err();
        assert!(why.contains("not signed"), "{why}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mods_from_servers_are_off_until_the_player_allows_them() {
        let files = [("m.hmod", wasm_mod("m", &["Host::dist#1"]))];
        let (root, catalog) = server_with("off", &files, 2, "off");
        assert_eq!(catalog.offer.items[0].kind, Kind::WasmMod);
        let mut client = crate::content_client::Receiver::at(root.join("cache"));
        let why = exchange(&catalog, &mut client, true, &mut Vec::new()).unwrap_err();
        assert!(why.contains("off"), "{why}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_player_is_asked_once_and_again_when_the_key_changes() {
        crate::content_client::set_thread_server("example.org");
        let files = [("m.hmod", wasm_mod("m", &["Host::dist#1"]))];
        let (root, catalog) = server_with("asked", &files, 3, "allow");
        let cache = root.join("cache");
        // A no drops the player, and nothing is remembered.
        let mut asked = Vec::new();
        let mut client = crate::content_client::Receiver::at(cache.clone());
        assert!(exchange(&catalog, &mut client, false, &mut asked).is_err());
        assert_eq!(asked.len(), 1);
        // A yes takes the mod; the next time nobody asks.
        let mut client = crate::content_client::Receiver::at(cache.clone());
        exchange(&catalog, &mut client, true, &mut asked).unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[1], (false, false));
        assert_eq!(client.received()[0].kind, Kind::WasmMod);
        let mut client = crate::content_client::Receiver::at(cache.clone());
        exchange(&catalog, &mut client, true, &mut asked).unwrap();
        assert_eq!(asked.len(), 2);
        // The same address with another key: asked again, loudly.
        let mut other = Catalog::scan(&root.join("server")).unwrap();
        other.sign(&ring::signature::Ed25519KeyPair::from_seed_unchecked(&[4; 32]).unwrap());
        let mut client = crate::content_client::Receiver::at(cache);
        exchange(&other, &mut client, true, &mut asked).unwrap();
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[2], (true, false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mod_that_reaches_for_files_is_refused_unless_every_function_is_allowed() {
        crate::content_client::set_thread_server("files.example.org");
        let files = [(
            "m.hmod",
            wasm_mod("m", &["Host::data_files#d9d4f097e8bd40e3"]),
        )];
        let (root, catalog) = server_with("denied", &files, 5, "allow");
        let mut client = crate::content_client::Receiver::at(root.join("cache"));
        let why = exchange(&catalog, &mut client, true, &mut Vec::new()).unwrap_err();
        assert!(why.contains("data_files"), "{why}");
        std::fs::write(
            root.join("cache").join(crate::content_client::SETTING_FILE),
            "allow_all",
        )
        .unwrap();
        let mut asked = Vec::new();
        let mut client = crate::content_client::Receiver::at(root.join("cache"));
        exchange(&catalog, &mut client, true, &mut asked).unwrap();
        // Approved before in the restricted profile: the same mods are not asked about again.
        assert!(asked.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
