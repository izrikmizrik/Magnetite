//! The server folder's files over the control API (docs/api/server.md): what the panel's Files page, the
//! launcher's server page and an agent (`horizon-server mcp`) list, read and edit.
//!
//! - **Inside the folder only.** A path is relative, `/`-separated, with no `.`, `..`, drive or backslash;
//!   after links are followed it must still be inside the server folder. `.horizon/` (the API's token, the
//!   sessions, the file history) is never listed, read or written.
//! - **Text only, and only some.** A file is edited when its extension is a settings or data format
//!   ([`EDITABLE`]) and it is valid UTF-8 under [`MAX_TEXT`]; scripts, programs, worlds and jars are not, so
//!   the API can't make the computer run something new. Any other file can be listed and downloaded.
//! - **`server.toml` keeps its guards.** A write may change only what `PATCH /api/v1/config` may
//!   ([`crate::settings::changeable_remotely`]): not `[engine]`, `[panel]`, `[api]` or `[discord]`.
//! - **Nothing is lost.** Before a file is replaced its old text goes to `.horizon/file-history/`, the last
//!   [`HISTORY`] versions of each file; a write names the modification time it read, and a file changed on
//!   disk since is refused (409) instead of overwritten.

use crate::http::{Request, Response};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The largest file read or written as text.
pub const MAX_TEXT: u64 = 5 * 1024 * 1024;
/// Old versions kept for each file.
pub const HISTORY: usize = 10;
/// Where the old versions go, under the server folder.
const HISTORY_DIR: &str = ".horizon/file-history";
/// The extensions edited as text: settings, data and logs. Not scripts (`sh`, `bat`, `ps1`, `js`, `lua`...).
const EDITABLE: [&str; 17] = [
    "toml",
    "properties",
    "json",
    "json5",
    "jsonc",
    "yml",
    "yaml",
    "txt",
    "cfg",
    "conf",
    "ini",
    "mcfunction",
    "mcmeta",
    "snbt",
    "csv",
    "md",
    "log",
];
/// The files the game reads only when it starts.
const AT_START: [&str; 2] = ["server.toml", "server.properties"];

/// The relative path a request names, checked, and its place on disk.
#[derive(Debug)]
pub struct Target {
    pub rel: String,
    pub path: PathBuf,
}

/// Checks `rel` (empty: the folder itself) and resolves it under `dir`. Links are followed, and the result
/// must still be in `dir`; a path that doesn't exist yet is resolved through its parent.
pub fn resolve(dir: &Path, rel: &str) -> Result<Target, String> {
    let rel = rel.trim().trim_matches('/');
    if rel.contains('\\') || rel.contains(':') || rel.contains('\0') {
        return Err("a path is relative and uses `/`".into());
    }
    let mut parts = Vec::new();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." {
            return Err("`.` and `..` aren't allowed in a path".into());
        }
        parts.push(part);
    }
    if parts
        .first()
        .is_some_and(|p| p.eq_ignore_ascii_case(".horizon"))
    {
        return Err(".horizon/ holds the API's token and is never shown".into());
    }
    let root = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = parts.iter().fold(root.clone(), |p, part| p.join(part));
    let real = match std::fs::canonicalize(&path) {
        Ok(real) => real,
        Err(_) => {
            let parent = path.parent().unwrap_or(&root);
            let real_parent =
                std::fs::canonicalize(parent).map_err(|_| "no such folder".to_string())?;
            real_parent.join(path.file_name().unwrap_or_default())
        }
    };
    if !real.starts_with(&root) {
        return Err("the path leads out of the server folder".into());
    }
    if real
        .strip_prefix(&root)
        .ok()
        .and_then(|r| r.components().next())
        .is_some_and(|c| matches!(c, Component::Normal(n) if n.eq_ignore_ascii_case(".horizon")))
    {
        return Err(".horizon/ holds the API's token and is never shown".into());
    }
    Ok(Target {
        rel: parts.join("/"),
        path: real,
    })
}

/// Whether a file with this name is edited as text.
pub fn editable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| EDITABLE.contains(&ext))
}

/// Whether the game reads this file only when it starts: a change waits for a restart.
pub fn needs_restart(rel: &str) -> bool {
    AT_START.contains(&rel) || rel.starts_with("mods/") || rel.starts_with("config/")
}

fn modified_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// `GET /api/v1/files?path=`: a folder's entries, folders first.
pub fn list(dir: &Path, request: &Request) -> Response {
    let target = match resolve(dir, &request.param_decoded("path").unwrap_or_default()) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    let entries = match std::fs::read_dir(&target.path) {
        Ok(entries) => entries,
        Err(e) => return Response::error(404, &format!("{}: {e}", target.rel)),
    };
    let mut list: Vec<(bool, String, Value)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if target.rel.is_empty() && name.eq_ignore_ascii_case(".horizon") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let is_dir = meta.is_dir();
            let value = json!({
                "name": name,
                "dir": is_dir,
                "bytes": if is_dir { 0 } else { meta.len() },
                "modified": modified_ms(&meta),
                "editable": !is_dir && editable_name(&name) && meta.len() <= MAX_TEXT,
            });
            Some((!is_dir, name.to_lowercase(), value))
        })
        .collect();
    list.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Response::json(
        200,
        &json!({ "path": target.rel, "entries": list.into_iter().map(|e| e.2).collect::<Vec<_>>() }),
    )
}

/// `GET /api/v1/files/read?path=[&version=]`: a text file (or one of its old versions) with what the editor
/// needs to save it back.
pub fn read(dir: &Path, request: &Request) -> Response {
    let target = match resolve(dir, &request.param_decoded("path").unwrap_or_default()) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    let path = match request.param_decoded("version").filter(|v| !v.is_empty()) {
        Some(version) => match history(dir, &target.rel)
            .into_iter()
            .find(|(id, _)| *id == version)
        {
            Some((id, _)) => history_dir(dir, &target.rel).join(id),
            None => return Response::error(404, "no such version (`files/history` lists them)"),
        },
        None => target.path.clone(),
    };
    let meta = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Response::error(400, "a folder: `GET /api/v1/files` lists it"),
        Err(e) => return Response::error(404, &format!("{}: {e}", target.rel)),
    };
    if meta.len() > MAX_TEXT {
        return Response::error(
            413,
            "over 5 MB: download it with `GET /api/v1/files/download`",
        );
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return Response::error(409, &e.to_string()),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Response::error(
            415,
            "not text: download it with `GET /api/v1/files/download`",
        );
    };
    let name = target.rel.rsplit('/').next().unwrap_or_default();
    Response::json(
        200,
        &json!({
            "path": target.rel,
            "text": text,
            "bytes": meta.len(),
            "modified": modified_ms(&meta),
            "editable": editable_name(name),
            "restart": needs_restart(&target.rel),
        }),
    )
}

/// `GET /api/v1/files/download?path=`: any file, as it is.
pub fn download(dir: &Path, request: &Request) -> Response {
    let target = match resolve(dir, &request.param_decoded("path").unwrap_or_default()) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    if !target.path.is_file() {
        return Response::error(404, "no such file");
    }
    let name = target.rel.rsplit('/').next().unwrap_or("file").to_owned();
    Response::file(target.path, &name)
}

/// What a text says about itself before it is saved: `Ok` with a line for the editor, or why it can't be.
pub fn check(rel: &str, old: Option<&str>, text: &str) -> Result<String, String> {
    let lower = rel.to_ascii_lowercase();
    if rel == "server.toml" {
        let new = horizon_server_launch::config::Config::parse(text)
            .map_err(|e| format!("server.toml: {e}"))?;
        if let Some(old) = old.and_then(|o| horizon_server_launch::config::Config::parse(o).ok()) {
            for key in changed_keys(&old, &new)? {
                if !crate::settings::changeable_remotely(&key) {
                    return Err(format!(
                        "{key} can't be changed from the panel or the API: edit server.toml on the server"
                    ));
                }
            }
        }
        return Ok("server.toml is valid".into());
    }
    if lower.ends_with(".toml") {
        toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
        return Ok("valid TOML".into());
    }
    if lower.ends_with(".json") || lower.ends_with(".mcmeta") {
        serde_json::from_str::<Value>(text).map_err(|e| e.to_string())?;
        return Ok("valid JSON".into());
    }
    Ok("saved as text".into())
}

/// The `section.key` names whose values differ between two settings files.
fn changed_keys(
    old: &horizon_server_launch::config::Config,
    new: &horizon_server_launch::config::Config,
) -> Result<Vec<String>, String> {
    let flat =
        |c: &horizon_server_launch::config::Config| -> Result<Vec<(String, toml::Value)>, String> {
            let table = toml::Table::try_from(c).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for (section, value) in table {
                match value {
                    toml::Value::Table(t) => {
                        out.extend(t.into_iter().map(|(k, v)| (format!("{section}.{k}"), v)))
                    }
                    other => out.push((section, other)),
                }
            }
            Ok(out)
        };
    let (a, b) = (flat(old)?, flat(new)?);
    let mut keys: Vec<String> = a
        .iter()
        .filter(|(k, v)| b.iter().find(|(k2, _)| k2 == k).map(|(_, v2)| v2) != Some(v))
        .map(|(k, _)| k.clone())
        .chain(
            b.iter()
                .filter(|(k, _)| !a.iter().any(|(k2, _)| k2 == k))
                .map(|(k, _)| k.clone()),
        )
        .collect();
    keys.sort();
    keys.dedup();
    Ok(keys)
}

/// `POST /api/v1/files/write` `{"path", "text", "modified"}`: saves a text file, keeping the old one.
pub fn write(dir: &Path, request: &Request) -> Response {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(v) => v,
        Err(e) => return Response::error(400, &format!("the body isn't JSON: {e}")),
    };
    let (Some(rel), Some(text)) = (body["path"].as_str(), body["text"].as_str()) else {
        return Response::error(400, "send {\"path\", \"text\", \"modified\"}");
    };
    let target = match resolve(dir, rel) {
        Ok(t) if !t.rel.is_empty() => t,
        Ok(_) => return Response::error(400, "name a file"),
        Err(e) => return Response::error(400, &e),
    };
    let name = target.rel.rsplit('/').next().unwrap_or_default();
    if !editable_name(name) {
        return Response::error(
            403,
            "only settings, data and text files are edited here (not scripts or programs)",
        );
    }
    if text.len() as u64 > MAX_TEXT {
        return Response::error(413, "over 5 MB");
    }
    let old_meta = std::fs::metadata(&target.path).ok();
    if old_meta.as_ref().is_some_and(|m| !m.is_file()) {
        return Response::error(400, "a folder");
    }
    if let (Some(meta), Some(read_at)) = (&old_meta, body["modified"].as_u64())
        && modified_ms(meta) != read_at
    {
        return Response::error(
            409,
            "the file changed on disk since it was opened: open it again",
        );
    }
    let old = old_meta
        .as_ref()
        .and_then(|_| std::fs::read_to_string(&target.path).ok());
    let line = match check(&target.rel, old.as_deref(), text) {
        Ok(line) => line,
        Err(e) => return Response::error(422, &e),
    };
    if let Some(old) = &old {
        if old == text {
            return saved(&target, line);
        }
        if let Err(e) = keep(dir, &target.rel, old) {
            return Response::error(409, &format!("couldn't keep the old version: {e}"));
        }
    }
    if let Err(e) = replace(&target.path, text.as_bytes()) {
        return Response::error(409, &e);
    }
    saved(&target, line)
}

fn saved(target: &Target, check: String) -> Response {
    let modified = std::fs::metadata(&target.path)
        .map(|m| modified_ms(&m))
        .unwrap_or(0);
    Response::json(
        200,
        &json!({ "path": target.rel, "modified": modified, "check": check, "restart": needs_restart(&target.rel) }),
    )
}

/// Writes next to the file and renames over it, so a crash leaves the old file or the new one.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!(
        "{}horizon-tmp",
        path.extension()
            .map(|e| format!("{}.", e.to_string_lossy()))
            .unwrap_or_default()
    ));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

fn history_dir(dir: &Path, rel: &str) -> PathBuf {
    dir.join(HISTORY_DIR).join(rel)
}

/// The kept versions of a file, newest first: (id, bytes). An id is the time it was replaced, in ms.
pub fn history(dir: &Path, rel: &str) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(history_dir(dir, rel)) else {
        return Vec::new();
    };
    let mut list: Vec<(String, u64)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".bak")?;
            id.parse::<u64>().ok()?;
            Some((name, e.metadata().ok()?.len()))
        })
        .collect();
    list.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(b.0.cmp(&a.0)));
    list
}

/// Keeps `old` as the newest version of `rel` and drops all but the last [`HISTORY`].
fn keep(dir: &Path, rel: &str, old: &str) -> std::io::Result<()> {
    let folder = history_dir(dir, rel);
    std::fs::create_dir_all(&folder)?;
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    std::fs::write(folder.join(format!("{now}.bak")), old)?;
    for (id, _) in history(dir, rel).into_iter().skip(HISTORY) {
        let _ = std::fs::remove_file(folder.join(id));
    }
    Ok(())
}

/// `GET /api/v1/files/history?path=`: the kept versions, newest first.
pub fn list_history(dir: &Path, request: &Request) -> Response {
    let target = match resolve(dir, &request.param_decoded("path").unwrap_or_default()) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    let versions: Vec<Value> = history(dir, &target.rel)
        .into_iter()
        .map(|(id, bytes)| {
            let time = id.trim_end_matches(".bak").parse::<u64>().unwrap_or(0);
            json!({ "version": id, "time": time, "bytes": bytes })
        })
        .collect();
    Response::json(200, &json!({ "path": target.rel, "versions": versions }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("horizon-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".horizon")).unwrap();
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join(".horizon/api.json"), "{\"token\":\"secret\"}").unwrap();
        dir
    }

    fn request(method: &str, query: &str, body: Value) -> Request {
        Request {
            method: method.into(),
            path: String::new(),
            query: query.into(),
            headers: Vec::new(),
            body: if body.is_null() {
                Vec::new()
            } else {
                body.to_string().into_bytes()
            },
        }
    }

    #[test]
    fn paths_stay_inside_the_folder_and_out_of_horizon() {
        let dir = folder("paths");
        for bad in [
            "../x",
            "mods/../../x",
            ".horizon/api.json",
            ".HORIZON/api.json",
            "C:/Windows",
            "a\\b",
            "./server.toml",
        ] {
            assert!(resolve(&dir, bad).is_err(), "{bad}");
        }
        assert_eq!(resolve(&dir, "").unwrap().rel, "");
        assert_eq!(resolve(&dir, "/mods/").unwrap().rel, "mods");
        let listed = list(&dir, &request("GET", "path=", Value::Null));
        assert!(!listed.body.contains(".horizon"), "{}", listed.body);
        assert!(listed.body.contains("\"mods\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_keeps_the_old_text_and_refuses_a_stale_or_broken_one() {
        let dir = folder("write");
        std::fs::write(dir.join("mods/a.json"), "{\"a\":1}").unwrap();
        let read_back = |dir: &Path| -> Value {
            serde_json::from_str(&read(dir, &request("GET", "path=mods/a.json", Value::Null)).body)
                .unwrap()
        };
        let first = read_back(&dir);
        assert_eq!(first["text"], "{\"a\":1}");
        assert_eq!(first["restart"], true);
        let broken = write(
            &dir,
            &request(
                "POST",
                "",
                json!({ "path": "mods/a.json", "text": "{", "modified": first["modified"] }),
            ),
        );
        assert_eq!(broken.status, 422);
        let ok = write(
            &dir,
            &request(
                "POST",
                "",
                json!({ "path": "mods/a.json", "text": "{\"a\":2}", "modified": first["modified"] }),
            ),
        );
        assert_eq!(ok.status, 200, "{}", ok.body);
        assert_eq!(
            std::fs::read_to_string(dir.join("mods/a.json")).unwrap(),
            "{\"a\":2}"
        );
        let versions = history(&dir, "mods/a.json");
        assert_eq!(versions.len(), 1);
        let old: Value = serde_json::from_str(
            &read(
                &dir,
                &request(
                    "GET",
                    &format!("path=mods/a.json&version={}", versions[0].0),
                    Value::Null,
                ),
            )
            .body,
        )
        .unwrap();
        assert_eq!(old["text"], "{\"a\":1}");
        // The file read first has changed since.
        let stale = write(
            &dir,
            &request(
                "POST",
                "",
                json!({ "path": "mods/a.json", "text": "{}", "modified": 1 }),
            ),
        );
        assert_eq!(stale.status, 409);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scripts_and_programs_are_not_written() {
        let dir = folder("scripts");
        for name in [
            "start.sh",
            "run.bat",
            "x.ps1",
            "horizon-server.exe",
            "mods/m.jar",
            "mods/m.lua",
        ] {
            let r = write(
                &dir,
                &request("POST", "", json!({ "path": name, "text": "echo" })),
            );
            assert_eq!(r.status, 403, "{name}");
        }
        let r = write(
            &dir,
            &request(
                "POST",
                "",
                json!({ "path": ".horizon/api.json", "text": "{}" }),
            ),
        );
        assert_eq!(r.status, 400);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn server_toml_keeps_the_guards_of_the_config_api() {
        let old = "[gpu]\nenabled = false\n";
        assert!(check("server.toml", Some(old), "[gpu]\nenabled = true\n").is_ok());
        let e = check(
            "server.toml",
            Some(old),
            "[gpu]\nenabled = false\n[api]\nallow_public = true\n",
        )
        .unwrap_err();
        assert!(e.contains("api.allow_public"), "{e}");
        assert!(check("server.toml", Some(old), "[gpu]\nenabld = true\n").is_err());
    }
}
