//! Horizon's mod registry from inside the game (Options > Mods > Browse mods,
//! docs/design/mod-hotload.md): the same `index.json` the launcher reads, the
//! projects this game can install, and installing one exactly as the launcher
//! does (`launcher/src/browser/horizon.rs`, `install_version`): downloaded into
//! `mod-browser/downloads/`, checked against the index (size, SHA-256, the
//! author's signature, the file's own manifest), moved into `horizon-mods/`
//! and recorded in `mod-browser.json`, so the launcher lists, updates and
//! removes it as one of its own.
//!
//! The launcher is a separate workspace, so this is the small part of it the
//! game needs. Everything here blocks: the game runs it on a worker
//! (`game/interface/mod_browser.rs`).
use crate::mod_browser::Listing;
use horizon_mod_package::index::{self, Index, Kind, Project, Trust, Version};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Where Magnetite's mod platform publishes its index (github.com/izrikmizrik/magnetite-mods,
/// Horizon's index format). Horizon's own registry is not asked: its mods come only with its
/// owners' leave (docs/unification/plan.md). A build may name another with `MAGNETITE_MOD_INDEX`.
pub const INDEX_URL: &str = match option_env!("MAGNETITE_MOD_INDEX") {
    Some(url) => url,
    None => "https://izrikmizrik.github.io/magnetite-mods/index.json",
};
/// The Minecraft version this game is: the registry's `game`.
pub const GAME: &str = horizon_core::version::VERSION_ID;
/// The platform's pages, `<SITE>/<id>`.
pub const SITE: &str = "https://izrikmizrik.github.io/magnetite-mods";
/// The last index fetched, beside `options.txt`: the launcher keeps its own copy there too.
pub const CACHE: &str = "mod-browser/horizon-index.json";
/// What the launcher's browser installed (`installed::MANIFEST`).
pub const MANIFEST: &str = "mod-browser.json";
/// Where a download waits for its checks.
const DOWNLOADS: &str = "mod-browser/downloads";
/// Larger than any index should be.
const MAX_INDEX: u64 = 16 << 20;
/// The game asks the registry by this name.
const AGENT: &str = concat!("Magnetite/", env!("CARGO_PKG_VERSION"), " (mod browser)");

/// Where the index comes from: `HORIZON_MOD_INDEX` (a file or an `https://`
/// address, for a test registry), else [`INDEX_URL`]; as the launcher reads it.
pub fn location() -> String {
    std::env::var("HORIZON_MOD_INDEX")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| INDEX_URL.to_owned())
}

/// A local test registry: its files may be `file://` paths.
fn is_local(at: &str) -> bool {
    !at.starts_with("https://")
}

/// The index from `at`, kept in `home`'s [`CACHE`]; the kept copy when the
/// registry can't be reached.
pub fn load_index(home: &Path, at: &str) -> Result<Index, String> {
    let local = is_local(at);
    let parse = |text: &str| match local {
        true => Index::parse_local(text),
        false => Index::parse(text),
    };
    let fetched = fetch_text(at).and_then(|text| parse(&text).map(|index| (index, text)));
    let cache = home.join(CACHE);
    match fetched {
        Ok((index, text)) => {
            if let Some(dir) = cache.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(&cache, text);
            Ok(index)
        }
        Err(e) => {
            let kept = fs::read_to_string(&cache).map_err(|_| e.clone())?;
            parse(&kept).map_err(|_| e)
        }
    }
}

fn fetch_text(at: &str) -> Result<String, String> {
    if !at.starts_with("https://") {
        return fs::read_to_string(at).map_err(|e| format!("{at}: {e}"));
    }
    let response = ureq::get(at)
        .set("User-Agent", AGENT)
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("the mod registry answered {code}"),
            ureq::Error::Transport(t) => format!("the mod registry can't be reached: {t}"),
        })?;
    let mut text = String::new();
    response
        .into_reader()
        .take(MAX_INDEX)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}

/// The version of content mod `p` this game installs: the newest for this
/// Minecraft version that wasn't taken down and has no code.
pub fn installable<'a>(index: &Index, p: &'a Project) -> Option<&'a Version> {
    if p.kind != Kind::Mod {
        return None;
    }
    index
        .installable(p, GAME)
        .filter(|v| v.capabilities.known() == [horizon_mod_package::Capability::Registries])
}

/// The registry's projects the browser offers, most downloaded first: content
/// mods this game installs, with the version installed in `home` when there is
/// one.
pub fn listings(index: &Index, home: &Path) -> Vec<Listing> {
    listings_with(index, home, installable)
}

/// The version of mod `p` the phone launcher installs before the game starts: the newest for
/// this Minecraft version, content or WebAssembly (a `.hmod` without native code), whose
/// capabilities this build knows.
pub fn installable_any<'a>(index: &Index, p: &'a Project) -> Option<&'a Version> {
    if p.kind != Kind::Mod {
        return None;
    }
    index.installable(p, GAME)
}

/// [`listings`] of every mod the launcher installs ([`installable_any`]).
pub fn listings_any(index: &Index, home: &Path) -> Vec<Listing> {
    listings_with(index, home, installable_any)
}

/// [`installable_any`] on a PC, which also builds native mods into the game
/// (`native_build`): a native mod's newest version for this Minecraft version too.
pub fn installable_pc<'a>(index: &Index, p: &'a Project) -> Option<&'a Version> {
    if !matches!(p.kind, Kind::Mod | Kind::NativeMod) {
        return None;
    }
    index.installable(p, GAME)
}

/// The platform's mods a launcher installs: [`listings_pc`] on a PC, else [`listings_any`].
pub fn listings_for(index: &Index, home: &Path, pc: bool) -> Vec<Listing> {
    if pc {
        listings_pc(index, home)
    } else {
        listings_any(index, home)
    }
}

/// [`listings`] of every mod the PC launcher installs ([`installable_pc`]).
pub fn listings_pc(index: &Index, home: &Path) -> Vec<Listing> {
    listings_with(index, home, installable_pc)
}

fn listings_with(
    index: &Index,
    home: &Path,
    installable: for<'a> fn(&Index, &'a Project) -> Option<&'a Version>,
) -> Vec<Listing> {
    let installed = Installed::load(home).unwrap_or_default();
    let mut out: Vec<Listing> = index
        .projects
        .iter()
        .filter_map(|p| {
            let v = installable(index, p)?;
            Some(Listing {
                id: p.id.clone(),
                name: p.name.clone(),
                summary: p.summary.clone(),
                description: p.description.clone(),
                authors: p.authors.clone(),
                license: p.license.clone(),
                categories: p.categories.clone(),
                tags: p.tags.clone(),
                version: v.version.clone(),
                published: v.published.clone(),
                changelog: v.changelog.clone(),
                downloads: p.downloads,
                page: format!("{SITE}/{}", p.id),
                installed: installed.version_of(home, &p.id),
            })
        })
        .collect();
    out.sort_by(|a, b| b.downloads.cmp(&a.downloads).then(a.name.cmp(&b.name)));
    out
}

/// What [`install`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub id: String,
    pub version: String,
    /// Checked against the author's key, or unsigned (the SHA-256 still pins
    /// the reviewed file).
    pub verified: bool,
}

/// Installs the newest installable version of the registry's content mod `id`
/// into the game folder `home`, as the launcher does: `horizon-mods/<id>.hmod`,
/// recorded in `mod-browser.json`. Turning it on is the caller's
/// (`horizon-mods.txt` belongs to the game's settings). `get` downloads a file
/// of at most `max` bytes (the network, or a test's files).
pub fn install(
    index: &Index,
    home: &Path,
    id: &str,
    get: &dyn Fn(&str, u64) -> Result<Vec<u8>, String>,
) -> Result<Done, String> {
    install_with(index, home, id, get, installable, Code::Content)
}

/// [`install`] of any mod the launcher installs ([`installable_any`]): WebAssembly ones too.
pub fn install_any(
    index: &Index,
    home: &Path,
    id: &str,
    get: &dyn Fn(&str, u64) -> Result<Vec<u8>, String>,
) -> Result<Done, String> {
    install_with(index, home, id, get, installable_any, Code::Wasm)
}

/// [`install_any`] on a PC: native mods too, into `horizon-native-mods/`, for the launcher to
/// build into the game (`native_build`).
pub fn install_pc(
    index: &Index,
    home: &Path,
    id: &str,
    get: &dyn Fn(&str, u64) -> Result<Vec<u8>, String>,
) -> Result<Done, String> {
    install_with(index, home, id, get, installable_pc, Code::Native)
}

/// The most code an installer puts in the game folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Code {
    /// Content only: the game's own content browser.
    Content,
    /// WebAssembly and Lua too: the phone launcher.
    Wasm,
    /// Native too: the PC launcher, which builds it into the game.
    Native,
}

/// Why a package with code is refused where it can't be installed: native code but on a PC,
/// WebAssembly in the game's own content browser.
fn refuse_code(package: &horizon_mod_package::Package, code: Code) -> Result<(), String> {
    if (package.is_native() && code < Code::Native)
        || (package.manifest.wasm.is_some() && code < Code::Wasm)
    {
        return Err("code mods are installed and updated in the launcher".into());
    }
    Ok(())
}

fn install_with(
    index: &Index,
    home: &Path,
    id: &str,
    get: &dyn Fn(&str, u64) -> Result<Vec<u8>, String>,
    installable: for<'a> fn(&Index, &'a Project) -> Option<&'a Version>,
    code: Code,
) -> Result<Done, String> {
    let p = index
        .project(id)
        .ok_or_else(|| format!("{id} isn't on Magnetite's mod platform"))?;
    let v = installable(index, p)
        .ok_or_else(|| format!("{} has no version this game can install", p.name))?;
    let native = p.kind == Kind::NativeMod;
    let folder = if native {
        crate::mod_list::NATIVE_DIR
    } else {
        crate::mod_list::DIR
    };
    let relative = format!("{folder}/{id}.hmod");
    let target = home.join(&relative);
    // Share the entire read/modify/write transaction with the launcher's installers.
    let _lock = horizon_mod_package::install_lock::lock_home(home)
        .map_err(|e| format!("cannot lock mod browser in {}: {e}", home.display()))?;
    let mut list = Installed::load(home)?;
    let ours = list.position(id);
    let old_file = ours.and_then(|i| list.entries[i]["file"].as_str().map(str::to_owned));
    // A missing file does not relinquish the launcher's native pin or change its kind.
    if (ours.is_some() && old_file.as_deref() != Some(relative.as_str()))
        || (!native
            && home
                .join(crate::mod_list::NATIVE_DIR)
                .join(format!("{id}.hmod"))
                .exists())
    {
        return Err("code mods are installed and updated in the launcher".into());
    }
    if target.exists() && old_file.as_deref() == Some(relative.as_str()) {
        refuse_code(&horizon_mod_package::Package::read(&target)?, code)?;
    }
    if let Some(i) = ours
        && list.entries[i]["version"].as_str() == Some(v.version.as_str())
        && target.exists()
    {
        return Ok(Done {
            id: id.to_owned(),
            version: v.version.clone(),
            verified: list.entries[i]["verdict"].as_str() == Some("Verified"),
        });
    }
    // Never over a mod the player put there themselves.
    let theirs = target.exists() && old_file.as_deref() != Some(relative.as_str());
    if theirs || home.join(folder).join(id).is_dir() {
        return Err(format!(
            "a mod with the id {id} is already in {folder}: move it away first"
        ));
    }
    if let Some(other) = list.taken_by(&relative, id) {
        return Err(format!("{relative} belongs to {other}: remove it first"));
    }
    let bytes = get(&v.file.url, v.file.size)?;
    let staging = home.join(DOWNLOADS);
    fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let download = staging.join(format!("{id}.hmod.part"));
    fs::write(&download, &bytes).map_err(|e| format!("{}: {e}", download.display()))?;
    let checked = || -> Result<_, String> {
        let trust = index::check_file(index, p, v, &download)?;
        let package = horizon_mod_package::Package::read(&download)?;
        refuse_code(&package, code)?;
        if package.is_native() != native {
            return Err(format!(
                "{}'s file isn't the kind of mod its page says",
                p.name
            ));
        }
        Ok(trust)
    };
    let trust = checked().inspect_err(|_| {
        let _ = fs::remove_file(&download);
    })?;
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::rename(&download, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    let verified = trust == Trust::Verified;
    list.record(serde_json::json!({
        "source": "horizon",
        "project": p.id,
        "slug": p.id,
        "title": p.name,
        "kind": if native { "native-mod" } else { "mod" },
        "version": v.version,
        "number": v.version,
        "file": relative,
        "checksum": format!("SHA-256:{}", v.file.sha256),
        "page": format!("{SITE}/{}", p.id),
        "dependency": false,
        "verdict": if verified { "Verified" } else { "Unsigned" },
    }));
    list.save(home)?;
    Ok(Done {
        id: id.to_owned(),
        version: v.version.clone(),
        verified,
    })
}

/// The largest `.hmod` [`import`] copies.
const MAX_IMPORT: u64 = 256 << 20;

/// Why a file the player picked was not installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// It is no mod this build reads: what is wrong with it.
    NotAMod(String),
    /// A native mod, which is built into the game, not added to it.
    Native,
    /// A WebAssembly mod with its source alone, to be built first.
    Source,
    /// Larger than [`MAX_IMPORT`].
    TooBig,
    /// The files could not be changed.
    Files(String),
}

/// What [`import`] installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The mods it needs that aren't installed.
    pub missing: Vec<String>,
}

/// Installs the `.hmod` file at `from` into the game folder `home`: read as the game will read it,
/// then copied to `horizon-mods/<id>.hmod` over any version of the mod already there (a file with
/// the same id under another name goes, so the game doesn't find the mod twice). A mod the platform
/// installed becomes the player's own: its record goes. Turning it on is the caller's.
///
/// With `native` (a PC), a native mod goes to `horizon-native-mods/<id>.hmod` instead, for the
/// launcher to build into the game (`native_build`); without it, it is refused.
pub fn import(home: &Path, from: &Path, native: bool) -> Result<Imported, ImportError> {
    let files = ImportError::Files;
    let size = fs::metadata(from)
        .map_err(|e| files(format!("{}: {e}", from.display())))?
        .len();
    if size > MAX_IMPORT {
        return Err(ImportError::TooBig);
    }
    let package = horizon_mod_package::Package::read(from).map_err(ImportError::NotAMod)?;
    if package.is_native() && !native {
        return Err(ImportError::Native);
    }
    if package.manifest.wasm.is_some() && package.wasm(from).is_err() {
        return Err(ImportError::Source);
    }
    let dir = home.join(if package.is_native() {
        crate::mod_list::NATIVE_DIR
    } else {
        crate::mod_list::DIR
    });
    let manifest = package.manifest;
    fs::create_dir_all(&dir).map_err(|e| files(format!("{}: {e}", dir.display())))?;
    let _lock = horizon_mod_package::install_lock::lock_home(home)
        .map_err(|e| files(format!("cannot lock {}: {e}", home.display())))?;
    let staging = home.join(DOWNLOADS);
    fs::create_dir_all(&staging).map_err(|e| files(format!("{}: {e}", staging.display())))?;
    let part = staging.join(format!("{}.hmod.part", manifest.id));
    fs::copy(from, &part).map_err(|e| files(format!("{}: {e}", part.display())))?;
    let target = dir.join(format!("{}.hmod", manifest.id));
    let old = packages_of(home, &manifest.id);
    let placed = old
        .iter()
        .find(|path| path.is_dir())
        .map_or(Ok(()), |dir| Err(folder(dir)))
        .and_then(|()| fs::rename(&part, &target).map_err(|e| format!("{}: {e}", target.display())))
        .and_then(|()| {
            old.iter()
                .filter(|path| **path != target)
                .try_for_each(|path| remove_package(path))
        })
        .and_then(|()| forget(home, &manifest.id));
    if let Err(e) = placed {
        let _ = fs::remove_file(&part);
        return Err(files(e));
    }
    let installed: Vec<String> = crate::launcher_mods::installed(home)
        .into_iter()
        .map(|row| row.id)
        .collect();
    let missing = manifest
        .dependencies
        .iter()
        .filter(|(id, d)| !d.details().optional && !installed.contains(id))
        .map(|(id, _)| id.clone())
        .collect();
    Ok(Imported {
        id: manifest.id,
        name: manifest.name,
        version: manifest.version,
        missing,
    })
}

/// Removes mod `id` from the game folder `home`: its package and, if the platform installed it, its
/// record. The mod's own data and settings stay, for when the player puts it back.
pub fn remove(home: &Path, id: &str) -> Result<(), String> {
    let _lock = horizon_mod_package::install_lock::lock_home(home)
        .map_err(|e| format!("cannot lock {}: {e}", home.display()))?;
    for path in packages_of(home, id) {
        remove_package(&path)?;
    }
    forget(home, id)
}

/// The packages in `horizon-mods/` and `horizon-native-mods/` whose manifest says `id`: files, or
/// a folder being worked on.
fn packages_of(home: &Path, id: &str) -> Vec<PathBuf> {
    [crate::mod_list::DIR, crate::mod_list::NATIVE_DIR]
        .into_iter()
        .flat_map(|dir| fs::read_dir(home.join(dir)))
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() || path.extension().is_some_and(|e| e == "hmod"))
        .filter(|path| horizon_mod_package::Package::read(path).is_ok_and(|p| p.manifest.id == id))
        .collect()
}

/// A package's file goes; a folder is someone's work, which nothing here deletes.
fn remove_package(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        return Err(folder(path));
    }
    fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn folder(path: &Path) -> String {
    format!("{} is a folder: move it away by hand", path.display())
}

/// Drops the platform's record of `id`, if there is one.
fn forget(home: &Path, id: &str) -> Result<(), String> {
    let mut list = Installed::load(home)?;
    let before = list.entries.len();
    list.entries
        .retain(|e| !(e["source"] == "horizon" && e["project"] == id));
    if list.entries.len() != before {
        list.save(home)?;
    }
    Ok(())
}

/// Downloads `url` (at most `max` bytes): `https://` only, or a `file://` path
/// when the index itself is a local test registry.
pub fn download(url: &str, max: u64) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        if !is_local(&location()) {
            return Err(format!("{url} is not an https address"));
        }
        return fs::read(path).map_err(|e| format!("{path}: {e}"));
    }
    if !url.starts_with("https://") {
        return Err(format!("{url} is not an https address"));
    }
    let response = ureq::get(url)
        .set("User-Agent", AGENT)
        .call()
        .map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    response
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 > max {
        return Err(format!("{url} is larger than the index says"));
    }
    Ok(body)
}

/// `mod-browser.json`, kept as JSON values so the launcher's entries this
/// game doesn't model (Modrinth resource packs, ported Java mods) are written
/// back as they were.
#[derive(Debug, Default)]
struct Installed {
    entries: Vec<serde_json::Value>,
}

impl Installed {
    fn load(home: &Path) -> Result<Self, String> {
        let path = home.join(MANIFEST);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let entries = value["entries"]
            .as_array()
            .ok_or_else(|| format!("{}: entries must be an array", path.display()))?
            .clone();
        Ok(Self { entries })
    }

    fn save(&self, home: &Path) -> Result<(), String> {
        let path = home.join(MANIFEST);
        let part = home.join(format!(".{MANIFEST}.part"));
        let text = serde_json::to_string_pretty(&serde_json::json!({ "entries": self.entries }))
            .map_err(|e| e.to_string())?;
        fs::write(&part, text).map_err(|e| format!("{}: {e}", part.display()))?;
        fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The registry's entry for project `id`.
    fn position(&self, id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e["source"] == "horizon" && e["project"] == id)
    }

    /// The title of another entry that owns `file`.
    fn taken_by(&self, file: &str, id: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|e| e["file"] == file && !(e["source"] == "horizon" && e["project"] == id))
            .map(|e| e["title"].as_str().unwrap_or("another mod").to_owned())
    }

    fn record(&mut self, entry: serde_json::Value) {
        let id = entry["project"].clone();
        self.entries
            .retain(|e| !(e["source"] == "horizon" && e["project"] == id));
        self.entries.push(entry);
    }

    /// The version of `id` installed from the registry whose file is still
    /// there; for a `horizon-mods/<id>.hmod` put there another way, its
    /// manifest's version.
    fn version_of(&self, home: &Path, id: &str) -> Option<String> {
        if let Some(e) = self.position(id).map(|i| &self.entries[i])
            && let (Some(version), Some(file)) = (e["version"].as_str(), e["file"].as_str())
            && home.join(file).exists()
        {
            return Some(version.to_owned());
        }
        let path: PathBuf = home.join(crate::mod_list::DIR).join(format!("{id}.hmod"));
        horizon_mod_package::Package::read(&path)
            .ok()
            .filter(|p| p.manifest.id == id)
            .map(|p| p.manifest.version)
    }
}

#[cfg(test)]
mod tests;
