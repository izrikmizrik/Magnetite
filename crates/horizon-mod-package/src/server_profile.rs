//! The restricted profile of a WebAssembly mod a server sent (docs/design/server-content-delivery.md
//! §3.4): the game's calls such a mod may not import. Its imports are read before it loads; one
//! of these refuses the mod, by name.
//!
//! A mod reaches the game through one import per call, `horizon` `Owner::method#hash`; the
//! method's name is what is checked.

/// The server's mods this game plays, when it plays a server's profile (`--server-mod`): set
/// once, at the start, before any mod list is read.
static PLAYING: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
/// Their ids, read once from their packages.
static IDS: std::sync::OnceLock<std::collections::BTreeSet<String>> = std::sync::OnceLock::new();

/// This game plays a server's profile with `mods` (none: an ordinary game, nothing changes).
/// From then on the player's own list of mods is left alone: none of their mods is on
/// ([`crate::mod_list::ModList::load`]), the list is never written, and the wasm memory cap is
/// [`MEMORY_MIB`].
pub fn start(mods: &[std::path::PathBuf]) {
    if !mods.is_empty() {
        let _ = PLAYING.set(mods.to_vec());
    }
}

/// The server's mods this game plays (`--server-mod`): empty in an ordinary game.
pub fn playing() -> &'static [std::path::PathBuf] {
    PLAYING.get().map_or(&[], Vec::as_slice)
}

/// Whether this game plays a server's profile.
pub fn active() -> bool {
    PLAYING.get().is_some()
}

/// The ids of the server's mods this game plays: empty in an ordinary game.
pub fn mod_ids() -> &'static std::collections::BTreeSet<String> {
    IDS.get_or_init(|| {
        PLAYING
            .get()
            .into_iter()
            .flatten()
            .filter_map(|path| crate::Package::read(path).ok())
            .map(|package| package.manifest.id)
            .collect()
    })
}

/// The payload channels a server's mod declared outside its own namespace, as
/// `mod: channel`: empty when every one fits [`channel_allowed`]. `declared` is every
/// declaration's owner and channel; other mods' are not checked.
pub fn foreign_channels<'o, 'c>(
    declared: impl IntoIterator<Item = (&'o str, &'c str)>,
) -> Vec<String> {
    foreign_channels_of(mod_ids(), declared)
}

/// [`foreign_channels`] for the server's mods `ids`.
fn foreign_channels_of<'o, 'c>(
    ids: &std::collections::BTreeSet<String>,
    declared: impl IntoIterator<Item = (&'o str, &'c str)>,
) -> Vec<String> {
    declared
        .into_iter()
        .filter(|(owner, channel)| ids.contains(*owner) && !channel_allowed(owner, channel))
        .map(|(owner, channel)| format!("{owner}: {channel}"))
        .collect()
}

/// The calls a server's mod may not make: files (its folders are shared by every server that
/// sends the same mod), the clipboard, screenshots, the microphone, the player's own settings
/// files and profile lookups, which go to the network.
pub const DENIED: &[&str] = &[
    "config_files",
    "data_files",
    "world_data_files",
    "clipboard_text",
    "set_clipboard_text",
    "request_screenshot",
    "microphone_permission",
    "request_microphone",
    "start_microphone",
    "stop_microphone",
    "official_extra_settings",
    "profile_by_name",
    "profile_by_uuid",
];

/// The most memory a server's mod may have, in MiB: what its module asks for at the start is
/// checked here, the runtime caps its growth at this.
pub const MEMORY_MIB: u64 = 256;

/// The memory `module` asks for at the start, in MiB (its memories' minimum pages, summed).
pub fn initial_memory_mib(module: &[u8]) -> Result<u64, String> {
    let mut pages = 0u64;
    let mut add = |ty: wasmparser::MemoryType| {
        let page = ty.page_size_log2.map_or(65536, |log2| 1u64 << log2);
        pages = pages.saturating_add(ty.initial.saturating_mul(page) >> 16);
    };
    for payload in wasmparser::Parser::new(0).parse_all(module) {
        match payload.map_err(|e| e.to_string())? {
            wasmparser::Payload::MemorySection(reader) => {
                for memory in reader {
                    add(memory.map_err(|e| e.to_string())?);
                }
            }
            wasmparser::Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    if let wasmparser::TypeRef::Memory(ty) = import.map_err(|e| e.to_string())?.ty {
                        add(ty);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(pages.saturating_mul(64).div_ceil(1024))
}

/// Whether a server's mod `mod_id` may send or hear the payload channel `channel`: only its own
/// namespace (`<mod_id>:...`), so it can't speak for another mod or the game.
pub fn channel_allowed(mod_id: &str, channel: &str) -> bool {
    channel
        .split_once(':')
        .is_some_and(|(namespace, path)| namespace == mod_id && !path.is_empty())
}

/// Why `module` doesn't fit the restricted profile: its denied calls, and too much memory.
/// Empty when it fits.
pub fn refusals(module: &[u8]) -> Result<Vec<String>, String> {
    let mut out = refused_calls(module)?;
    let memory = initial_memory_mib(module)?;
    if memory > MEMORY_MIB {
        out.push(format!("{memory} MiB of memory (at most {MEMORY_MIB})"));
    }
    Ok(out)
}

/// The game's calls `module` imports, by method name, in the order it imports them.
pub fn imported_calls(module: &[u8]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(module) {
        let payload = payload.map_err(|e| e.to_string())?;
        if let wasmparser::Payload::ImportSection(reader) = payload {
            for import in reader.into_imports() {
                let import = import.map_err(|e| e.to_string())?;
                if import.module != "horizon" {
                    continue;
                }
                let call = import.name.split('#').next().unwrap_or(import.name);
                let method = call.rsplit("::").next().unwrap_or(call);
                out.push(method.to_owned());
            }
        }
    }
    Ok(out)
}

/// The denied calls `module` imports; empty when it fits the restricted profile.
pub fn refused_calls(module: &[u8]) -> Result<Vec<String>, String> {
    let mut refused: Vec<String> = imported_calls(module)?
        .into_iter()
        .filter(|m| DENIED.contains(&m.as_str()))
        .collect();
    refused.sort();
    refused.dedup();
    Ok(refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module importing `names` from `horizon`, written by hand.
    fn module(names: &[&str]) -> Vec<u8> {
        fn leb(mut n: usize, out: &mut Vec<u8>) {
            loop {
                let byte = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(byte);
                    break;
                }
                out.push(byte | 0x80);
            }
        }
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        // One type: () -> ().
        out.extend([1, 4, 1, 0x60, 0, 0]);
        let mut imports = Vec::new();
        leb(names.len(), &mut imports);
        for name in names {
            for s in ["horizon", name] {
                leb(s.len(), &mut imports);
                imports.extend(s.as_bytes());
            }
            imports.extend([0, 0]);
        }
        out.push(2);
        leb(imports.len(), &mut out);
        out.extend(imports);
        out
    }

    #[test]
    fn denied_calls_are_found_by_their_method() {
        let m = module(&[
            "Host::block_entity#695575bea5991467",
            "ClientHost::set_clipboard_text#0000000000000001",
            "Host::data_files#d9d4f097e8bd40e3",
        ]);
        assert_eq!(
            imported_calls(&m).unwrap(),
            ["block_entity", "set_clipboard_text", "data_files"]
        );
        assert_eq!(
            refused_calls(&m).unwrap(),
            ["data_files", "set_clipboard_text"]
        );
        assert!(
            refused_calls(&module(&["Host::dist#1"]))
                .unwrap()
                .is_empty()
        );
        assert!(refused_calls(b"not wasm").is_err());
    }

    /// A module with one memory of `pages` 64 KiB pages.
    fn with_memory(pages: u8) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        out.extend([5, 3, 1, 0, pages]);
        out
    }

    #[test]
    fn memory_and_channels_are_limited() {
        assert_eq!(initial_memory_mib(&with_memory(16)).unwrap(), 1);
        assert!(refusals(&with_memory(16)).unwrap().is_empty());
        // 4097 pages: just over 256 MiB, written as a two-byte LEB128.
        let mut big = b"\0asm\x01\0\0\0".to_vec();
        big.extend([5, 4, 1, 0, 0x81, 0x20]);
        assert_eq!(initial_memory_mib(&big).unwrap(), 257);
        assert_eq!(refusals(&big).unwrap(), ["257 MiB of memory (at most 256)"]);
        assert!(channel_allowed("wings", "wings:flap"));
        assert!(!channel_allowed("wings", "minecraft:brand"));
        assert!(!channel_allowed("wings", "wingsx:flap"));
        assert!(!channel_allowed("wings", "wings:"));
        assert!(!channel_allowed("wings", "wings"));
        // Only the server's mods are held to it.
        let ids = ["wings".to_owned()].into_iter().collect();
        let declared = [
            ("wings", "wings:flap"),
            ("wings", "minimap:sync"),
            ("minimap", "minimap:sync"),
            ("minimap", "wings:flap"),
        ];
        assert_eq!(foreign_channels_of(&ids, declared), ["wings: minimap:sync"]);
        // An ordinary game plays no server's mods: nothing is held to it.
        assert!(!active() && foreign_channels(declared).is_empty());
    }
}
