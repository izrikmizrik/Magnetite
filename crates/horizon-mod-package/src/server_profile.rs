//! The restricted profile of a WebAssembly mod a server sent (docs/design/server-content-delivery.md
//! §3.4): the game's calls such a mod may not import. Its imports are read before it loads; one
//! of these refuses the mod, by name.
//!
//! A mod reaches the game through one import per call, `horizon` `Owner::method#hash`; the
//! method's name is what is checked.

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
}
