//! A server folder's files as the panels edit them: the web panel and agents through the control API
//! (`horizon-server`'s `files.rs`, which adds the API's own limits), the launcher's Server page directly, on
//! the same computer, with no API in between.
//!
//! - **Inside the folder only.** A path is relative, `/`-separated, with no `.`, `..`, drive or backslash;
//!   after links are followed it must still be inside the server folder. `.horizon/` (the API's token, the
//!   sessions, the file history) is never listed, read or written.
//! - **Text only, and only some.** A file is edited when its extension is a settings or data format
//!   ([`EDITABLE`]) and it is valid UTF-8 under [`MAX_TEXT`]; scripts, programs, worlds and jars are not.
//! - **Checked before it is saved.** `server.toml` as the server reads it, other TOML and JSON for syntax.
//! - **Nothing is lost.** Before a file is replaced its old text goes to `.horizon/file-history/`, the last
//!   [`HISTORY`] versions of each file; a write names the modification time it read, and a file changed on
//!   disk since is refused instead of overwritten.
//!
//! Errors carry the HTTP status the API answers with them.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The largest file read or written as text.
pub const MAX_TEXT: u64 = 5 * 1024 * 1024;
/// Old versions kept for each file.
pub const HISTORY: usize = 10;
/// Where the old versions go, under the server folder.
const HISTORY_DIR: &str = ".horizon/file-history";
/// The extensions edited as text: settings, data and logs. Not scripts (`sh`, `bat`, `ps1`, `js`, `lua`...).
pub const EDITABLE: [&str; 17] = [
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

/// An error and the HTTP status the API answers with it.
pub type Error = (u16, String);

/// The relative path a request names, checked, and its place on disk.
#[derive(Debug)]
pub struct Target {
    pub rel: String,
    pub path: PathBuf,
}

const HIDDEN: &str = ".horizon/ holds the API's token and is never shown";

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
        return Err(HIDDEN.into());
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
        return Err(HIDDEN.into());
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

pub fn modified_ms(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// One entry of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
    /// Milliseconds since 1970.
    pub modified: u64,
    pub editable: bool,
}

/// A folder's entries, folders first, then by name; `.horizon/` left out. Answers the folder's checked
/// relative path too.
pub fn list(dir: &Path, rel: &str) -> Result<(String, Vec<Entry>), Error> {
    let target = resolve(dir, rel).map_err(|e| (400, e))?;
    let entries =
        std::fs::read_dir(&target.path).map_err(|e| (404, format!("{}: {e}", target.rel)))?;
    let mut list: Vec<Entry> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if target.rel.is_empty() && name.eq_ignore_ascii_case(".horizon") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let dir = meta.is_dir();
            Some(Entry {
                editable: !dir && editable_name(&name) && meta.len() <= MAX_TEXT,
                bytes: if dir { 0 } else { meta.len() },
                modified: modified_ms(&meta),
                dir,
                name,
            })
        })
        .collect();
    list.sort_by(|a, b| (!a.dir, a.name.to_lowercase()).cmp(&(!b.dir, b.name.to_lowercase())));
    Ok((target.rel, list))
}

/// A text file as the editor needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFile {
    pub rel: String,
    pub text: String,
    pub bytes: u64,
    /// Milliseconds since 1970: give it back to [`write`].
    pub modified: u64,
    pub editable: bool,
    pub restart: bool,
}

/// A text file, or one of its kept versions (`version`, as [`history`] names it).
pub fn read(dir: &Path, rel: &str, version: Option<&str>) -> Result<TextFile, Error> {
    let target = resolve(dir, rel).map_err(|e| (400, e))?;
    let path = match version.filter(|v| !v.is_empty()) {
        Some(version) => match history(dir, &target.rel)
            .into_iter()
            .find(|(id, _)| id == version)
        {
            Some((id, _)) => history_dir(dir, &target.rel).join(id),
            None => return Err((404, "no such version (`files/history` lists them)".into())),
        },
        None => target.path.clone(),
    };
    let meta = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Err((400, "a folder: `GET /api/v1/files` lists it".into())),
        Err(e) => return Err((404, format!("{}: {e}", target.rel))),
    };
    if meta.len() > MAX_TEXT {
        return Err((
            413,
            "over 5 MB: download it with `GET /api/v1/files/download`".into(),
        ));
    }
    let bytes = std::fs::read(&path).map_err(|e| (409, e.to_string()))?;
    let text = String::from_utf8(bytes).map_err(|_| {
        (
            415,
            "not text: download it with `GET /api/v1/files/download`".to_owned(),
        )
    })?;
    let name = target.rel.rsplit('/').next().unwrap_or_default();
    Ok(TextFile {
        editable: editable_name(name),
        restart: needs_restart(&target.rel),
        bytes: meta.len(),
        modified: modified_ms(&meta),
        rel: target.rel,
        text,
    })
}

/// Whether a text can be saved as this file: `Ok` with a line for the editor, or why not.
pub fn syntax(rel: &str, text: &str) -> Result<String, String> {
    let lower = rel.to_ascii_lowercase();
    if rel == "server.toml" {
        crate::config::Config::parse(text).map_err(|e| format!("server.toml: {e}"))?;
        return Ok("server.toml is valid".into());
    }
    if lower.ends_with(".toml") {
        toml::from_str::<toml::Table>(text).map_err(|e| e.to_string())?;
        return Ok("valid TOML".into());
    }
    if lower.ends_with(".json") || lower.ends_with(".mcmeta") {
        serde_json::from_str::<serde_json::Value>(text).map_err(|e| e.to_string())?;
        return Ok("valid JSON".into());
    }
    Ok("saved as text".into())
}

/// What a save answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub rel: String,
    pub modified: u64,
    /// [`syntax`]'s line.
    pub check: String,
    pub restart: bool,
}

/// Saves a text file, keeping the old one. `read_at` is the `modified` the editor read (none: a new file, or
/// no check); `guard` sees the old text and the new and may refuse (the API's limits on `server.toml`).
pub fn write(
    dir: &Path,
    rel: &str,
    text: &str,
    read_at: Option<u64>,
    guard: impl FnOnce(&str, Option<&str>, &str) -> Result<(), String>,
) -> Result<Saved, Error> {
    let target = match resolve(dir, rel) {
        Ok(t) if !t.rel.is_empty() => t,
        Ok(_) => return Err((400, "name a file".into())),
        Err(e) => return Err((400, e)),
    };
    let name = target.rel.rsplit('/').next().unwrap_or_default();
    if !editable_name(name) {
        return Err((
            403,
            "only settings, data and text files are edited here (not scripts or programs)".into(),
        ));
    }
    if text.len() as u64 > MAX_TEXT {
        return Err((413, "over 5 MB".into()));
    }
    let old_meta = std::fs::metadata(&target.path).ok();
    if old_meta.as_ref().is_some_and(|m| !m.is_file()) {
        return Err((400, "a folder".into()));
    }
    if let (Some(meta), Some(read_at)) = (&old_meta, read_at)
        && modified_ms(meta) != read_at
    {
        return Err((
            409,
            "the file changed on disk since it was opened: open it again".into(),
        ));
    }
    let old = old_meta
        .as_ref()
        .and_then(|_| std::fs::read_to_string(&target.path).ok());
    let check = syntax(&target.rel, text).map_err(|e| (422, e))?;
    guard(&target.rel, old.as_deref(), text).map_err(|e| (422, e))?;
    if let Some(old) = &old {
        if old != text {
            keep(dir, &target.rel, old)
                .map_err(|e| (409, format!("couldn't keep the old version: {e}")))?;
            replace(&target.path, text.as_bytes()).map_err(|e| (409, e))?;
        }
    } else {
        replace(&target.path, text.as_bytes()).map_err(|e| (409, e))?;
    }
    let modified = std::fs::metadata(&target.path)
        .map(|m| modified_ms(&m))
        .unwrap_or(0);
    Ok(Saved {
        restart: needs_restart(&target.rel),
        rel: target.rel,
        modified,
        check,
    })
}

/// Writes next to the file and renames over it, so a crash leaves the old file or the new one.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".horizon-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

fn history_dir(dir: &Path, rel: &str) -> PathBuf {
    dir.join(HISTORY_DIR).join(rel)
}

/// The kept versions of a file, newest first: (id, bytes). An id is the time it was replaced, in ms, and
/// `.bak`.
pub fn history(dir: &Path, rel: &str) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(history_dir(dir, rel)) else {
        return Vec::new();
    };
    let mut list: Vec<(u64, String, u64)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let time = name.strip_suffix(".bak")?.parse::<u64>().ok()?;
            Some((time, name, e.metadata().ok()?.len()))
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, id, bytes)| (id, bytes)).collect()
}

/// Keeps `old` as the newest version of `rel` and drops all but the last [`HISTORY`].
fn keep(dir: &Path, rel: &str, old: &str) -> std::io::Result<()> {
    let folder = history_dir(dir, rel);
    std::fs::create_dir_all(&folder)?;
    let mut now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    // Two saves in one millisecond keep both.
    while folder.join(format!("{now}.bak")).exists() {
        now += 1;
    }
    std::fs::write(folder.join(format!("{now}.bak")), old)?;
    for (id, _) in history(dir, rel).into_iter().skip(HISTORY) {
        let _ = std::fs::remove_file(folder.join(id));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "horizon-launch-files-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".horizon")).unwrap();
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join(".horizon/api.json"), "{\"token\":\"secret\"}").unwrap();
        dir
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
        let (_, entries) = list(&dir, "").unwrap();
        assert!(entries.iter().all(|e| e.name != ".horizon"));
        assert!(entries.iter().any(|e| e.name == "mods" && e.dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_keeps_the_old_text_and_refuses_a_stale_or_broken_one() {
        let dir = folder("write");
        std::fs::write(dir.join("mods/a.json"), "{\"a\":1}").unwrap();
        let first = read(&dir, "mods/a.json", None).unwrap();
        assert_eq!(first.text, "{\"a\":1}");
        assert!(first.restart);
        let ok_guard = |_: &str, _: Option<&str>, _: &str| Ok(());
        assert_eq!(
            write(&dir, "mods/a.json", "{", Some(first.modified), ok_guard)
                .unwrap_err()
                .0,
            422
        );
        write(
            &dir,
            "mods/a.json",
            "{\"a\":2}",
            Some(first.modified),
            ok_guard,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("mods/a.json")).unwrap(),
            "{\"a\":2}"
        );
        let versions = history(&dir, "mods/a.json");
        assert_eq!(versions.len(), 1);
        assert_eq!(
            read(&dir, "mods/a.json", Some(&versions[0].0))
                .unwrap()
                .text,
            "{\"a\":1}"
        );
        assert_eq!(
            write(&dir, "mods/a.json", "{}", Some(1), ok_guard)
                .unwrap_err()
                .0,
            409
        );
        let refused = write(&dir, "mods/a.json", "{}", None, |_, _, _| Err("no".into()));
        assert_eq!(refused.unwrap_err(), (422, "no".into()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_last_versions_are_kept() {
        let dir = folder("keep");
        std::fs::write(dir.join("notes.txt"), "0").unwrap();
        for i in 1..=HISTORY + 3 {
            write(&dir, "notes.txt", &i.to_string(), None, |_, _, _| Ok(())).unwrap();
        }
        let versions = history(&dir, "notes.txt");
        assert_eq!(versions.len(), HISTORY);
        assert_eq!(
            read(&dir, "notes.txt", Some(&versions[0].0)).unwrap().text,
            (HISTORY + 2).to_string()
        );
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
            let e = write(&dir, name, "echo", None, |_, _, _| Ok(())).unwrap_err();
            assert_eq!(e.0, 403, "{name}");
        }
        assert_eq!(
            write(&dir, ".horizon/api.json", "{}", None, |_, _, _| Ok(()))
                .unwrap_err()
                .0,
            400
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
