//! The server folder's files over the control API (docs/api/server.md): what the panel's Files page and an
//! agent (`horizon-server mcp`) list, read and edit. The rules (inside the folder only, never `.horizon/`,
//! only settings and text, checked, old versions kept) are `horizon_server_launch::files`, which the
//! launcher's Server page uses directly; this adds the API's own limit:
//!
//! - **`server.toml` keeps its guards.** A write through the API may change only what `PATCH /api/v1/config`
//!   may ([`crate::settings::changeable_remotely`]): not `[engine]`, `[panel]`, `[api]` or `[discord]`.

use crate::http::{Request, Response};
use horizon_server_launch::files as core;
use serde_json::{Value, json};
use std::path::Path;

fn path_param(request: &Request) -> String {
    request.param_decoded("path").unwrap_or_default()
}

fn failed((status, message): core::Error) -> Response {
    Response::error(status, &message)
}

/// `GET /api/v1/files?path=`: a folder's entries, folders first.
pub fn list(dir: &Path, request: &Request) -> Response {
    match core::list(dir, &path_param(request)) {
        Ok((rel, entries)) => {
            let entries: Vec<Value> = entries
                .into_iter()
                .map(|e| {
                    json!({ "name": e.name, "dir": e.dir, "bytes": e.bytes, "modified": e.modified, "editable": e.editable })
                })
                .collect();
            Response::json(200, &json!({ "path": rel, "entries": entries }))
        }
        Err(e) => failed(e),
    }
}

/// `GET /api/v1/files/read?path=[&version=]`: a text file (or one of its old versions) with what the editor
/// needs to save it back.
pub fn read(dir: &Path, request: &Request) -> Response {
    let version = request.param_decoded("version");
    match core::read(dir, &path_param(request), version.as_deref()) {
        Ok(f) => Response::json(
            200,
            &json!({
                "path": f.rel,
                "text": f.text,
                "bytes": f.bytes,
                "modified": f.modified,
                "editable": f.editable && version.as_deref().is_none_or(str::is_empty),
                "restart": f.restart,
            }),
        ),
        Err(e) => failed(e),
    }
}

/// `GET /api/v1/files/download?path=`: any file, as it is.
pub fn download(dir: &Path, request: &Request) -> Response {
    let target = match core::resolve(dir, &path_param(request)) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    if !target.path.is_file() {
        return Response::error(404, "no such file");
    }
    let name = target.rel.rsplit('/').next().unwrap_or("file").to_owned();
    Response::file(target.path, &name)
}

/// The API's limit on `server.toml`: the keys a write changes must be ones `PATCH /api/v1/config` may.
fn guard(rel: &str, old: Option<&str>, text: &str, owner: bool) -> Result<(), String> {
    if rel != "server.toml" {
        return Ok(());
    }
    let Some(old) = old.and_then(|o| horizon_server_launch::config::Config::parse(o).ok()) else {
        return Ok(());
    };
    let new = horizon_server_launch::config::Config::parse(text)?;
    for key in changed_keys(&old, &new)? {
        if !crate::settings::changeable(&key, owner) {
            return Err(format!(
                "{key} can't be changed from the panel or the API: edit server.toml on the server"
            ));
        }
    }
    Ok(())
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
pub fn write(dir: &Path, request: &Request, owner: bool) -> Response {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(v) => v,
        Err(e) => return Response::error(400, &format!("the body isn't JSON: {e}")),
    };
    let (Some(rel), Some(text)) = (body["path"].as_str(), body["text"].as_str()) else {
        return Response::error(400, "send {\"path\", \"text\", \"modified\"}");
    };
    let checked = |rel: &str, old: Option<&str>, text: &str| guard(rel, old, text, owner);
    match core::write(dir, rel, text, body["modified"].as_u64(), checked) {
        Ok(s) => Response::json(
            200,
            &json!({ "path": s.rel, "modified": s.modified, "check": s.check, "restart": s.restart }),
        ),
        Err(e) => failed(e),
    }
}

/// `GET /api/v1/files/history?path=`: the kept versions, newest first.
pub fn list_history(dir: &Path, request: &Request) -> Response {
    let target = match core::resolve(dir, &path_param(request)) {
        Ok(t) => t,
        Err(e) => return Response::error(400, &e),
    };
    let versions: Vec<Value> = core::history(dir, &target.rel)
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

    fn request(query: &str, body: Value) -> Request {
        Request {
            method: "GET".into(),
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
    fn server_toml_keeps_the_guards_of_the_config_api() {
        let old = "[gpu]\nenabled = false\n";
        assert!(guard("server.toml", Some(old), "[gpu]\nenabled = true\n", false).is_ok());
        let public = "[gpu]\nenabled = false\n[api]\nallow_public = true\n";
        let e = guard("server.toml", Some(old), public, false).unwrap_err();
        assert!(e.contains("api.allow_public"), "{e}");
        // The owner (the panel, the main token) may.
        assert!(guard("server.toml", Some(old), public, true).is_ok());
    }

    #[test]
    fn the_routes_answer_json_and_decode_paths() {
        let dir = std::env::temp_dir().join(format!("horizon-files-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".horizon")).unwrap();
        std::fs::write(dir.join("мой файл.txt"), "привет").unwrap();
        let listed = list(&dir, &request("path=", Value::Null));
        assert!(!listed.body.contains(".horizon"), "{}", listed.body);
        let encoded = "path=%D0%BC%D0%BE%D0%B9%20%D1%84%D0%B0%D0%B9%D0%BB.txt";
        let read_back: Value =
            serde_json::from_str(&read(&dir, &request(encoded, Value::Null)).body).unwrap();
        assert_eq!(read_back["text"], "привет");
        let saved = write(
            &dir,
            &request(
                "",
                json!({ "path": "мой файл.txt", "text": "пока", "modified": read_back["modified"] }),
            ),
            true,
        );
        assert_eq!(saved.status, 200, "{}", saved.body);
        let versions: Value =
            serde_json::from_str(&list_history(&dir, &request(encoded, Value::Null)).body).unwrap();
        assert_eq!(versions["versions"].as_array().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
