//! Native mods on a PC (docs/magnetite/modding.md, "Native mods on a PC"): Magnetite built again from its own source
//! with the mods compiled in, on the player's computer, with the Rust the player installed.
//!
//! - The mods are `.hmod` packages with Rust source in the game folder's `horizon-native-mods/`,
//!   each on unless `horizon-mods.txt` turns it off ([`ModList::disabled`]).
//! - The source is this build's own commit ([`build`]), downloaded once from GitHub
//!   ([`SOURCE_URL`]), or a checkout named by [`SOURCE_VAR`].
//! - A workspace of its own, `native-build/work/`, holds a generated crate whose `main` is
//!   Magnetite's (`horizon_game::magnetite::run`) with the mods' entries, and each mod's crate,
//!   its SDK path dependencies pointed at the source. The source itself is never changed.
//! - `cargo build --profile fast` makes the program; it goes to `native-build/bin/` with each mod's
//!   package unpacked beside it in `horizon-native-mods/` (the game reads their `assets/` and `data/`
//!   there) and `build.json`, the key of the mods and the build it holds ([`key`]).
//! - Play then starts that program ([`ready`]) instead of the game in this process.
//!
//! What the source route does not build yet is refused by name ([`unsupported`]): injections,
//! mixins and other source edits of the game, internals, build scripts, Java jars and path
//! dependencies other than the SDK's.
use horizon_mod_package::mod_list::{ModList, NATIVE_DIR};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// The commit this program was built from (`horizon_mod_host::GAME_BUILD_ID`), which Magnetite's
/// `main` gives ([`set_build`]): the source a native build compiles. Unset, nothing is built.
static BUILD: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
/// Where a commit's source is downloaded from: this URL and the commit.
pub const SOURCE_URL: &str = "https://codeload.github.com/izrikmizrik/Magnetite/zip/";
/// A checkout to build from instead of the download (a developer's, or a copy for offline use).
pub const SOURCE_VAR: &str = "MAGNETITE_NATIVE_SOURCE";
/// The game folder's folder for native builds.
pub const FOLDER: &str = "native-build";
/// The built program's name, in `native-build/bin/`.
pub const PROGRAM: &str = if cfg!(windows) {
    "magnetite-native.exe"
} else {
    "magnetite-native"
};
/// The first argument that starts the built program's game directly, with the launcher's
/// arguments after it, instead of its own launcher.
pub const GAME_ARG: &str = "--magnetite-game";
/// The record beside the built program.
const RECORD: &str = "build.json";
/// The most a source download may be.
const MAX_SOURCE: u64 = 1 << 30;
/// The SDK's crates as a mod names them (`.horizon/sdk/api/crates/<name>`).
const SDK_CRATES: &str = "/crates/";

/// Names the commit this program was built from; the first call wins.
pub fn set_build(commit: &'static str) {
    let _ = BUILD.set(commit);
}

/// The commit [`set_build`] gave, when it is one (40 hex digits).
pub fn build() -> Option<&'static str> {
    BUILD
        .get()
        .copied()
        .filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// One native mod installed in the game folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeMod {
    pub id: String,
    pub name: String,
    pub version: String,
    /// `client`, `server` or `both`, as `mod_api::Side` names it.
    side: String,
    /// The package: a `.hmod` file or a folder.
    pub path: PathBuf,
    /// The package's SHA-256 (a folder's: of its files, by path).
    pub sha256: String,
    /// On unless `horizon-mods.txt` turns it off.
    pub on: bool,
    /// What the source route can't build in it, when anything.
    pub unsupported: Option<String>,
}

/// The native mods in `game_dir`'s `horizon-native-mods/`, by id.
pub fn installed(game_dir: &Path) -> Vec<NativeMod> {
    let list = ModList::load(game_dir);
    let dir = game_dir.join(NATIVE_DIR);
    let mut mods: Vec<NativeMod> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() || path.extension().is_some_and(|e| e == "hmod"))
        .filter_map(|path| {
            let package = match horizon_mod_package::Package::read(&path) {
                Ok(package) if package.is_native() => package,
                Ok(_) => return None,
                Err(e) => {
                    log::warn!("Magnetite: {} is no native mod: {e}", path.display());
                    return None;
                }
            };
            let m = &package.manifest;
            Some(NativeMod {
                id: m.id.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                side: format!("{:?}", m.side),
                sha256: digest(&path).ok()?,
                on: !list.disabled.contains(&m.id),
                unsupported: unsupported(m, &path),
                path,
            })
        })
        .collect();
    mods.sort_by(|a, b| a.id.cmp(&b.id));
    mods.dedup_by(|a, b| a.id == b.id);
    mods
}

/// The mods a build holds: those turned on.
pub fn wanted(game_dir: &Path) -> Vec<NativeMod> {
    installed(game_dir).into_iter().filter(|m| m.on).collect()
}

/// What the source route can't build in a mod, said for the player, or `None`.
pub fn unsupported(m: &horizon_mod_package::Manifest, package: &Path) -> Option<String> {
    let mut what = Vec::new();
    if !m.inject.is_empty() {
        what.push("[[inject]]");
    }
    if let Some(native) = &m.native {
        if !native.mixin.is_empty()
            || !native.module.is_empty()
            || !native.bridge.is_empty()
            || !native.state.is_empty()
        {
            what.push("[[native.mixin]]");
        }
        if !native.r#loop.is_empty() {
            what.push("[[native.loop]]");
        }
    }
    if !m.internals.is_empty() {
        what.push("internals");
    }
    if !m.jar.is_empty() {
        what.push("jar");
    }
    if has_file(package, "build.rs") {
        what.push("build.rs");
    }
    (!what.is_empty()).then(|| what.join(", "))
}

/// Whether the package holds `name` at its top.
fn has_file(package: &Path, name: &str) -> bool {
    if package.is_dir() {
        return package.join(name).is_file();
    }
    std::fs::File::open(package)
        .ok()
        .and_then(|file| zip::ZipArchive::new(file).ok())
        .is_some_and(|mut zip| zip.by_name(name).is_ok())
}

/// The key of a build: the source's commit and each mod's id and hash, in id order.
pub fn key(commit: &str, mods: &[NativeMod]) -> String {
    let mut hash = Sha256::new();
    hash.update(commit.as_bytes());
    for m in mods {
        hash.update(b"\n");
        hash.update(m.id.as_bytes());
        hash.update(b" ");
        hash.update(m.sha256.as_bytes());
    }
    hex(&hash.finalize())
}

/// Where native builds live in `game_dir`.
pub fn folder(game_dir: &Path) -> PathBuf {
    game_dir.join(FOLDER)
}

/// What Play does about native mods.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// No native mod is on: the game in this process.
    #[default]
    None,
    /// The built program holds exactly the mods that are on.
    Ready(PathBuf),
    /// Mods are on that no build holds yet, or not as they are now.
    Stale,
}

/// [`Status`] for `game_dir` now.
pub fn status(game_dir: &Path) -> Status {
    let mods = wanted(game_dir);
    if mods.is_empty() {
        return Status::None;
    }
    let bin = folder(game_dir).join("bin");
    let program = bin.join(PROGRAM);
    let built = std::fs::read(bin.join(RECORD))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|record| record["key"].as_str().map(str::to_owned));
    let wanted = build().map(|commit| key(commit, &mods));
    if program.is_file() && wanted.is_some() && built == wanted {
        Status::Ready(program)
    } else {
        Status::Stale
    }
}

/// The built program Play starts, when the mods that are on are built.
pub fn ready(game_dir: &Path) -> Option<PathBuf> {
    match status(game_dir) {
        Status::Ready(program) => Some(program),
        _ => None,
    }
}

/// Starts `program`'s game with the launcher's `args` and leaves this process: the built program
/// is the whole game, this one only the launcher that chose it.
pub fn hand_over(program: &Path, args: &[String]) -> ! {
    log::info!("Magnetite: playing the native build {}", program.display());
    match Command::new(program).arg(GAME_ARG).args(args).spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            eprintln!(
                "Magnetite: the native build {} did not start: {e}",
                program.display()
            );
            std::process::exit(1);
        }
    }
}

/// `cargo`, as the player installed it: on the `PATH`, else rustup's folder.
pub fn cargo() -> Option<PathBuf> {
    let name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let on_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    });
    on_path.or_else(|| {
        let home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")))?;
        Some(home.join("bin").join(name)).filter(|path| path.is_file())
    })
}

/// The compile-time settings of this build that the native build must keep: sign-in, the game's
/// files, the version, the mod platform and the icon.
fn build_env() -> Vec<(&'static str, &'static str)> {
    [
        (
            "MAGNETITE_MSA_CLIENT_ID",
            option_env!("MAGNETITE_MSA_CLIENT_ID"),
        ),
        ("MAGNETITE_TABLES_URL", option_env!("MAGNETITE_TABLES_URL")),
        (
            "MAGNETITE_TABLES_SHA256",
            option_env!("MAGNETITE_TABLES_SHA256"),
        ),
        ("MAGNETITE_VERSION", option_env!("MAGNETITE_VERSION")),
        ("MAGNETITE_MOD_INDEX", option_env!("MAGNETITE_MOD_INDEX")),
        (
            "MAGNETITE_ICON_VARIANT",
            option_env!("MAGNETITE_ICON_VARIANT"),
        ),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

/// The generated crate's `Cargo.toml`: Magnetite and the mods, each named `mod_<i>`.
pub fn game_manifest(source: &Path, mods: &[PathBuf]) -> String {
    let crate_path = |name: &str| toml_string(&source.join("crates").join(name));
    let mut text = String::from(
        "[package]\nname = \"magnetite-native\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n",
    );
    text.push_str("[[bin]]\nname = \"magnetite-native\"\npath = \"src/main.rs\"\n\n");
    text.push_str("[build-dependencies]\nwinresource = \"0.1\"\n\n[dependencies]\n");
    text.push_str(&format!(
        "horizon-game = {{ path = {} }}\n",
        crate_path("horizon-game")
    ));
    text.push_str(&format!(
        "mod_api = {{ package = \"horizon-mod-api\", path = {} }}\n",
        crate_path("horizon-mod-api")
    ));
    for (i, dir) in mods.iter().enumerate() {
        text.push_str(&format!(
            "mod_{i} = {{ package = {}, path = {} }}\n",
            toml_quote(&package_name(dir).unwrap_or_default()),
            toml_string(dir)
        ));
    }
    text
}

/// The generated crate's `build.rs`: the icon and main-thread stack `magnetite.exe` gets
/// (`packaging/windows/exe.rs` of the source, which finds the source's root two folders above the
/// crate it builds for).
pub fn game_build_script(source: &Path) -> String {
    let exe = source.join("packaging/windows/exe.rs");
    let crate_dir = source.join("crates/horizon-game");
    format!(
        "//! Generated by the launcher (native_build.rs).\n\
         #[path = {:?}]\nmod windows_exe;\n\n\
         fn main() {{\n    \
         // This script runs alone: nothing reads the environment while it changes.\n    \
         unsafe {{ std::env::set_var(\"CARGO_MANIFEST_DIR\", {:?}) }};\n    \
         windows_exe::resources(\"magnetite-native\");\n}}\n",
        exe.to_string_lossy(),
        crate_dir.to_string_lossy(),
    )
}

/// The generated crate's `main.rs`: Magnetite with the mods' entries and inventory.
pub fn game_main(mods: &[NativeMod]) -> String {
    let mut text = String::from(
        "//! Magnetite with native mods built in, generated by the launcher (native_build.rs).\n\
         #![forbid(unsafe_code)]\n\n\
         static BUILT: &[mod_api::__private::native::BuiltMod] = &[\n",
    );
    for m in mods {
        text.push_str(&format!(
            "    mod_api::__private::native::BuiltMod {{ id: {:?}, version: {:?}, side: mod_api::Side::{} }},\n",
            m.id, m.version, m.side
        ));
    }
    text.push_str("];\n\nfn entries() -> Vec<mod_api::ModEntry> {\n    vec![\n");
    for (i, m) in mods.iter().enumerate() {
        text.push_str(&format!(
            "        mod_api::ModEntry::new({:?}, mod_{i}::hooks()),\n",
            m.id
        ));
    }
    text.push_str(
        "    ]\n}\n\nfn main() {\n    horizon_game::magnetite::run(entries, BUILT);\n}\n",
    );
    text
}

/// A mod's `Cargo.toml` for the workspace: the SDK's crates from the source, no workspace or
/// dev-dependencies of its own. Any other path dependency is refused, by mod.
pub fn mod_manifest(text: &str, source: &Path, id: &str) -> Result<String, String> {
    let mut cargo: toml::Table = text.parse().map_err(|e| format!("{id}: Cargo.toml: {e}"))?;
    cargo.remove("workspace");
    cargo.remove("dev-dependencies");
    if cargo.contains_key("build-dependencies") {
        return Err(format!("{id}: build-dependencies"));
    }
    let point = |deps: &mut toml::Table| -> Result<(), String> {
        for (name, dep) in deps.iter_mut() {
            let Some(path) = dep.get("path").and_then(|p| p.as_str()).map(str::to_owned) else {
                continue;
            };
            let unix = path.replace('\\', "/");
            let sdk = unix
                .contains(".horizon/sdk/")
                .then(|| {
                    unix.rsplit_once(SDK_CRATES)
                        .map(|(_, krate)| krate.trim_end_matches('/'))
                })
                .flatten()
                .filter(|krate| !krate.is_empty() && !krate.contains('/'));
            let Some(krate) = sdk else {
                return Err(format!("{id}: the path dependency {name} ({path})"));
            };
            let to = source.join("crates").join(krate);
            if !to.join("Cargo.toml").is_file() {
                return Err(format!("{id}: {name}: no crate {krate} in this Magnetite"));
            }
            dep.as_table_mut()
                .expect("a dependency with a path is a table")
                .insert("path".into(), to.to_string_lossy().into_owned().into());
        }
        Ok(())
    };
    if let Some(deps) = cargo.get_mut("dependencies").and_then(|d| d.as_table_mut()) {
        point(deps)?;
    }
    if let Some(targets) = cargo.get_mut("target").and_then(|t| t.as_table_mut()) {
        for (_, target) in targets.iter_mut() {
            if let Some(table) = target.as_table_mut() {
                table.remove("dev-dependencies");
                if table.contains_key("build-dependencies") {
                    return Err(format!("{id}: build-dependencies"));
                }
                if let Some(deps) = table.get_mut("dependencies").and_then(|d| d.as_table_mut()) {
                    point(deps)?;
                }
            }
        }
    }
    toml::to_string(&cargo).map_err(|e| e.to_string())
}

/// The workspace's `Cargo.toml`: its members, and the source's patches (paths made absolute) and
/// profiles, which only a workspace's root applies.
pub fn workspace_manifest(source_manifest: &str, source: &Path) -> Result<String, String> {
    let root: toml::Table = source_manifest
        .parse()
        .map_err(|e| format!("the source's Cargo.toml: {e}"))?;
    let mut out = toml::Table::new();
    let mut workspace = toml::Table::new();
    workspace.insert(
        "members".into(),
        toml::Value::Array(vec!["game".into(), "mods/*".into()]),
    );
    workspace.insert("resolver".into(), "2".into());
    out.insert("workspace".into(), workspace.into());
    if let Some(patch) = root.get("patch").and_then(|p| p.as_table()) {
        let mut patch = patch.clone();
        for (_, registry) in patch.iter_mut() {
            for (_, dep) in registry.as_table_mut().into_iter().flatten() {
                if let Some(table) = dep.as_table_mut()
                    && let Some(path) = table.get("path").and_then(|p| p.as_str())
                {
                    let absolute = source.join(path).to_string_lossy().into_owned();
                    table.insert("path".into(), absolute.into());
                }
            }
        }
        out.insert("patch".into(), patch.into());
    }
    if let Some(profile) = root.get("profile") {
        out.insert("profile".into(), profile.clone());
    }
    toml::to_string(&out).map_err(|e| e.to_string())
}

/// The package name in a crate folder's `Cargo.toml`.
fn package_name(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let cargo: toml::Table = text.parse().ok()?;
    cargo
        .get("package")?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

fn toml_string(path: &Path) -> String {
    toml_quote(&path.to_string_lossy())
}

fn toml_quote(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The SHA-256 of a package: a file's bytes, or a folder's files by path.
fn digest(path: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    if path.is_dir() {
        let mut files = Vec::new();
        walk(path, path, &mut files)?;
        files.sort();
        for file in files {
            hash.update(file.to_string_lossy().as_bytes());
            hash.update(std::fs::read(path.join(&file))?);
        }
    } else {
        let mut file = std::fs::File::open(path)?;
        std::io::copy(&mut file, &mut hash)?;
    }
    Ok(hex(&hash.finalize()))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(root, &path, out)?;
        } else {
            out.push(path.strip_prefix(root).unwrap_or(&path).to_owned());
        }
    }
    Ok(())
}

/// A package's files in `to`: a folder copied, a `.hmod` unpacked (names that would leave `to`
/// are refused).
fn unpack(package: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    if package.is_dir() {
        let mut files = Vec::new();
        walk(package, package, &mut files).map_err(|e| e.to_string())?;
        for file in files {
            let target = to.join(&file);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(package.join(&file), &target).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let file = std::fs::File::open(package).map_err(|e| format!("{}: {e}", package.display()))?;
    unzip(file, to, false)
}

/// A zip's files in `to`; with `strip`, without the one folder every name starts with (GitHub's
/// source archives).
fn unzip(file: std::fs::File, to: &Path, strip: bool) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            return Err(format!(
                "{}: a name outside the archive",
                String::from_utf8_lossy(entry.name_raw())
            ));
        };
        let name = if strip {
            let mut parts = name.components();
            parts.next();
            parts.as_path().to_owned()
        } else {
            name
        };
        if name.as_os_str().is_empty() {
            continue;
        }
        let target = to.join(&name);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out =
            std::fs::File::create(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `bytes` in whole megabytes, for a line.
pub fn megabytes(bytes: u64) -> String {
    format!("{:.0}", bytes as f64 / 1_048_576.0)
}

/// Where a build stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Reading the mods and finding Rust.
    Checking,
    /// Downloading this build's source: bytes so far, and of how many when known.
    Source { done: u64, total: Option<u64> },
    /// Compiling: crates done, and about how many there are.
    Compiling { done: u32, total: u32 },
    /// Putting the program and the mods' files in place.
    Installing,
    /// Built: Play starts it.
    Done,
    /// Stopped by the player.
    Cancelled,
    /// Failed: why, in a line, and the compiler's last lines.
    Failed { why: Failure, log: Vec<String> },
}

/// Why a build failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No `cargo`: the player installs Rust (rustup.rs).
    NoRust,
    /// No native mod is on.
    NoMods,
    /// A mod uses what the source route doesn't build: mod, and what.
    Unsupported(String, String),
    /// The source did not download.
    Source(String),
    /// The compiler stopped with an error.
    Compile,
    /// Files could not be written: why.
    Files(String),
}

/// A build running on a thread of its own.
pub struct Builder {
    phase: Arc<Mutex<Phase>>,
    child: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

impl Builder {
    /// Builds the mods that are on in `game_dir`.
    pub fn start(game_dir: PathBuf) -> Self {
        let phase = Arc::new(Mutex::new(Phase::Checking));
        let child = Arc::new(Mutex::new(None));
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let builder = Self {
            phase: phase.clone(),
            child: child.clone(),
            cancelled: cancelled.clone(),
        };
        let spawned = std::thread::Builder::new()
            .name("native-build".into())
            .spawn(move || {
                let set = |p: Phase| *phase.lock().expect("phase") = p;
                let end = match compile(&game_dir, &set, &child, &cancelled) {
                    Ok(()) => Phase::Done,
                    Err(_) if cancelled.load(std::sync::atomic::Ordering::Relaxed) => {
                        Phase::Cancelled
                    }
                    Err((why, log)) => {
                        log::warn!(
                            "Magnetite: the native build failed: {why:?}\n{}",
                            log.join("\n")
                        );
                        Phase::Failed { why, log }
                    }
                };
                set(end);
            });
        if let Err(e) = spawned {
            *builder.phase.lock().expect("phase") = Phase::Failed {
                why: Failure::Files(e.to_string()),
                log: Vec::new(),
            };
        }
        builder
    }

    /// Where it stands now.
    pub fn phase(&self) -> Phase {
        self.phase.lock().expect("phase").clone()
    }

    /// Whether it has ended, one way or another.
    pub fn ended(&self) -> bool {
        matches!(
            self.phase(),
            Phase::Done | Phase::Cancelled | Phase::Failed { .. }
        )
    }

    /// Stops the compiler; the build ends as [`Phase::Cancelled`].
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(child) = self.child.lock().expect("child").as_mut() {
            let _ = child.kill();
        }
    }
}

type Failed = (Failure, Vec<String>);

fn files(e: impl std::fmt::Display) -> Failed {
    (Failure::Files(e.to_string()), Vec::new())
}

fn compile(
    game_dir: &Path,
    set: &dyn Fn(Phase),
    child: &Mutex<Option<Child>>,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<(), Failed> {
    let mods = wanted(game_dir);
    if mods.is_empty() {
        return Err((Failure::NoMods, Vec::new()));
    }
    if let Some(m) = mods.iter().find(|m| m.unsupported.is_some()) {
        let what = m.unsupported.clone().unwrap_or_default();
        return Err((Failure::Unsupported(m.name.clone(), what), Vec::new()));
    }
    let commit = build().ok_or((
        Failure::Source("this build names no commit".into()),
        Vec::new(),
    ))?;
    let cargo = cargo().ok_or((Failure::NoRust, Vec::new()))?;
    let root = folder(game_dir);
    let source = source(&root, commit, set, cancelled)?;
    let work = root.join("work");
    // The mods' crates, as the workspace builds them.
    let crates = work.join("mods");
    let _ = std::fs::remove_dir_all(&crates);
    let mut dirs = Vec::new();
    for m in &mods {
        let dir = crates.join(&m.id);
        unpack(&m.path, &dir).map_err(files)?;
        let text = std::fs::read_to_string(dir.join("Cargo.toml"))
            .map_err(|e| files(format!("{}: Cargo.toml: {e}", m.id)))?;
        let text = mod_manifest(&text, &source, &m.id)
            .map_err(|what| (Failure::Unsupported(m.name.clone(), what), Vec::new()))?;
        std::fs::write(dir.join("Cargo.toml"), text).map_err(files)?;
        let _ = std::fs::remove_file(dir.join("Cargo.lock"));
        dirs.push(dir);
    }
    let game = work.join("game");
    std::fs::create_dir_all(game.join("src")).map_err(files)?;
    std::fs::write(game.join("Cargo.toml"), game_manifest(&source, &dirs)).map_err(files)?;
    std::fs::write(game.join("src/main.rs"), game_main(&mods)).map_err(files)?;
    std::fs::write(game.join("build.rs"), game_build_script(&source)).map_err(files)?;
    let root_manifest = std::fs::read_to_string(source.join("Cargo.toml")).map_err(files)?;
    std::fs::write(
        work.join("Cargo.toml"),
        workspace_manifest(&root_manifest, &source).map_err(files)?,
    )
    .map_err(files)?;
    // The source's lock, so the game compiles with the crates it was tested with; cargo adds the
    // mods' own.
    if !work.join("Cargo.lock").is_file() || stamp(&work) != commit {
        std::fs::copy(source.join("Cargo.lock"), work.join("Cargo.lock")).map_err(files)?;
        std::fs::write(work.join(".source"), commit).map_err(files)?;
    }
    let total = std::fs::read_to_string(work.join("Cargo.lock"))
        .map(|lock| lock.matches("[[package]]").count() as u32)
        .unwrap_or(0);
    set(Phase::Compiling { done: 0, total });
    let target = root.join("target");
    let mut command = Command::new(&cargo);
    command
        .current_dir(&work)
        .args([
            "build",
            "--profile",
            "fast",
            "-p",
            "magnetite-native",
            "--color",
            "never",
        ])
        .env("CARGO_TARGET_DIR", &target)
        .env("HORIZON_GAME_BUILD_ID", commit)
        .envs(build_env())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window over the launcher.
        command.creation_flags(0x0800_0000);
    }
    let mut spawned = command
        .spawn()
        .map_err(|e| files(format!("{}: {e}", cargo.display())))?;
    let stderr = spawned.stderr.take().expect("piped");
    *child.lock().expect("child") = Some(spawned);
    let mut tail: Vec<String> = Vec::new();
    let mut done = 0;
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        if line.trim_start().starts_with("Compiling ") {
            done += 1;
            set(Phase::Compiling {
                done,
                total: total.max(done),
            });
        }
        tail.push(line);
        if tail.len() > 60 {
            tail.remove(0);
        }
    }
    let status = child
        .lock()
        .expect("child")
        .take()
        .map(|mut c| c.wait())
        .transpose()
        .map_err(files)?;
    if cancelled.load(std::sync::atomic::Ordering::Relaxed) || !status.is_some_and(|s| s.success())
    {
        return Err((Failure::Compile, tail));
    }
    set(Phase::Installing);
    install(game_dir, commit, &target.join("fast").join(PROGRAM), &mods).map_err(files)
}

/// What `.source` in a folder says: the commit it was made for.
fn stamp(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(".source")).unwrap_or_default()
}

/// The source of `commit`: [`SOURCE_VAR`]'s checkout, else `native-build/source/<commit>/`,
/// downloaded and unpacked once.
fn source(
    root: &Path,
    commit: &str,
    set: &dyn Fn(Phase),
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<PathBuf, Failed> {
    if let Some(dir) = std::env::var_os(SOURCE_VAR).filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(dir);
        return if dir.join("Cargo.toml").is_file() {
            Ok(dir)
        } else {
            Err((
                Failure::Source(format!("{SOURCE_VAR}: no Cargo.toml in {}", dir.display())),
                Vec::new(),
            ))
        };
    }
    let sources = root.join("source");
    let dir = sources.join(commit);
    if stamp(&dir) == commit {
        return Ok(dir);
    }
    std::fs::create_dir_all(&sources).map_err(files)?;
    let fail = |why: String| (Failure::Source(why), Vec::new());
    let url = format!("{SOURCE_URL}{commit}");
    let response = ureq::get(&url)
        .set("User-Agent", "Magnetite")
        .call()
        .map_err(|e| fail(e.to_string()))?;
    let total = response
        .header("Content-Length")
        .and_then(|n| n.parse().ok());
    let part = sources.join(format!("{commit}.zip.part"));
    let mut out = std::fs::File::create(&part).map_err(files)?;
    let mut body = response.into_reader().take(MAX_SOURCE);
    let mut buffer = vec![0; 1 << 16];
    let mut done = 0u64;
    loop {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = std::fs::remove_file(&part);
            return Err(fail("cancelled".into()));
        }
        let n = body.read(&mut buffer).map_err(|e| fail(e.to_string()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n]).map_err(files)?;
        done += n as u64;
        set(Phase::Source { done, total });
    }
    drop(out);
    let unpacking = sources.join(format!("{commit}.partial"));
    let _ = std::fs::remove_dir_all(&unpacking);
    let zip = std::fs::File::open(&part).map_err(files)?;
    unzip(zip, &unpacking, true).map_err(fail)?;
    let _ = std::fs::remove_file(&part);
    std::fs::write(unpacking.join(".source"), commit).map_err(files)?;
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&unpacking, &dir).map_err(files)?;
    // Sources of older builds go: one is all a build reads.
    for entry in std::fs::read_dir(&sources).into_iter().flatten().flatten() {
        if entry.path() != dir {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(dir)
}

/// The built program and the mods' packages into `native-build/bin/`, then its record.
fn install(game_dir: &Path, commit: &str, built: &Path, mods: &[NativeMod]) -> Result<(), String> {
    let bin = folder(game_dir).join("bin");
    let _ = std::fs::remove_file(bin.join(RECORD));
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let program = bin.join(PROGRAM);
    let fresh = bin.join(format!("{PROGRAM}.new"));
    std::fs::copy(built, &fresh).map_err(|e| format!("{}: {e}", built.display()))?;
    std::fs::rename(&fresh, &program).map_err(|e| e.to_string())?;
    // The WebAssembly standard library the game's wasm mods link against sits beside the program.
    if let Some(here) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned))
    {
        let std_wasm = here.join("horizon-wasm-std.wasm");
        if std_wasm.is_file() {
            let _ = std::fs::copy(&std_wasm, bin.join("horizon-wasm-std.wasm"));
        }
    }
    let packages = bin.join(NATIVE_DIR);
    let _ = std::fs::remove_dir_all(&packages);
    for m in mods {
        unpack(&m.path, &packages.join(&m.id))?;
    }
    let record = serde_json::json!({
        "key": key(commit, mods),
        "commit": commit,
        "mods": mods.iter().map(|m| serde_json::json!({
            "id": m.id, "version": m.version, "sha256": m.sha256,
        })).collect::<Vec<_>>(),
    });
    std::fs::write(bin.join(RECORD), record.to_string()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str) -> NativeMod {
        NativeMod {
            id: id.into(),
            name: id.into(),
            version: "1.0.0".into(),
            side: "Both".into(),
            path: PathBuf::from(format!("{id}.hmod")),
            sha256: format!("{id}-hash"),
            on: true,
            unsupported: None,
        }
    }

    #[test]
    fn the_key_changes_with_a_mod_or_the_build() {
        let one = key("a", &[sample("x")]);
        assert_eq!(one, key("a", &[sample("x")]));
        assert_ne!(one, key("b", &[sample("x")]));
        assert_ne!(one, key("a", &[sample("x"), sample("y")]));
        let mut changed = sample("x");
        changed.sha256 = "other".into();
        assert_ne!(one, key("a", &[changed]));
    }

    #[test]
    fn main_lists_each_mod_as_its_crate() {
        let main = game_main(&[sample("alpha"), sample("beta")]);
        assert!(main.contains("ModEntry::new(\"alpha\", mod_0::hooks())"));
        assert!(main.contains("ModEntry::new(\"beta\", mod_1::hooks())"));
        assert!(main.contains("id: \"beta\", version: \"1.0.0\", side: mod_api::Side::Both"));
        assert!(main.contains("horizon_game::magnetite::run(entries, BUILT)"));
    }

    #[test]
    fn a_mods_sdk_path_points_at_the_source_and_others_are_refused() {
        let source = std::env::temp_dir().join(format!("native-source-{}", std::process::id()));
        std::fs::create_dir_all(source.join("crates/horizon-mod-api")).unwrap();
        std::fs::write(source.join("crates/horizon-mod-api/Cargo.toml"), "").unwrap();
        let text = "[package]\nname = \"mod-x\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
            [dependencies]\nhorizon-mod-api = { path = \".horizon/sdk/api/crates/horizon-mod-api\" }\nserde = \"1\"\n\n\
            [dev-dependencies]\ntempfile = \"3\"\n";
        let out = mod_manifest(text, &source, "x").unwrap();
        let cargo: toml::Table = out.parse().unwrap();
        let path = cargo["dependencies"]["horizon-mod-api"]["path"]
            .as_str()
            .unwrap();
        assert_eq!(Path::new(path), source.join("crates/horizon-mod-api"));
        assert_eq!(cargo["dependencies"]["serde"].as_str(), Some("1"));
        assert!(!cargo.contains_key("dev-dependencies"));
        let other = text.replace(".horizon/sdk/api/crates/horizon-mod-api", "../elsewhere");
        assert!(
            mod_manifest(&other, &source, "x")
                .unwrap_err()
                .contains("path dependency")
        );
        let _ = std::fs::remove_dir_all(&source);
    }

    #[test]
    fn the_workspace_keeps_the_sources_patches_and_profiles() {
        let source = Path::new("/src/magnetite");
        let root = "[workspace]\nmembers = [\"crates/a\"]\n\n[patch.crates-io]\nwinit = { path = \"third_party/winit\" }\n\n[profile.fast]\ninherits = \"release\"\nlto = false\n";
        let out: toml::Table = workspace_manifest(root, source).unwrap().parse().unwrap();
        let path = out["patch"]["crates-io"]["winit"]["path"].as_str().unwrap();
        assert_eq!(Path::new(path), source.join("third_party/winit"));
        assert_eq!(out["profile"]["fast"]["lto"].as_bool(), Some(false));
        let members = out["workspace"]["members"].as_array().unwrap();
        assert_eq!(members.len(), 2);
    }

    #[test]
    fn no_native_mods_plays_the_game_here() {
        let dir = std::env::temp_dir().join(format!("native-none-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(NATIVE_DIR)).unwrap();
        assert_eq!(status(&dir), Status::None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real build: the starter native mod of `cargo horizon-mod new --template native`, compiled
    /// into Magnetite from this checkout. Slow (the whole game): run it on purpose,
    /// `MAGNETITE_NATIVE_SOURCE=$PWD cargo test -p horizon-client-lib --lib native_build::tests::a_real_build -- --ignored`.
    #[test]
    #[ignore]
    fn a_real_build() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let head = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap();
        let head: &'static str = String::from_utf8(head.stdout)
            .unwrap()
            .trim()
            .to_owned()
            .leak();
        set_build(head);
        assert_eq!(
            std::env::var_os(SOURCE_VAR)
                .map(PathBuf::from)
                .and_then(|p| p.canonicalize().ok()),
            Some(repo.clone()),
            "run it with {SOURCE_VAR} set to this checkout"
        );
        let game = std::env::var_os("MAGNETITE_NATIVE_E2E_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("magnetite-native-e2e"));
        let package = game.join(NATIVE_DIR).join("hello");
        let _ = std::fs::remove_dir_all(&package);
        std::fs::create_dir_all(package.join("src")).unwrap();
        let template = repo.join("crates/cargo-horizon-mod/template/native");
        let fill = |text: String| {
            text.replace("{id}", "hello")
                .replace("{name}", "Hello")
                .replace("{metadata}", "")
        };
        let manifest = fill(std::fs::read_to_string(template.join("horizon-mod.toml")).unwrap())
            + &format!(
                "\n[native]\ngame = \"26.3\"\nhorizon = \"{head}\"\nmixins = \"{}\"\n",
                horizon_mod_package::mixins_tool::REV
            );
        std::fs::write(package.join("horizon-mod.toml"), manifest).unwrap();
        std::fs::write(
            package.join("Cargo.toml"),
            fill(std::fs::read_to_string(template.join("api.toml")).unwrap()),
        )
        .unwrap();
        std::fs::write(
            package.join("src/lib.rs"),
            fill(std::fs::read_to_string(template.join("lib.rs")).unwrap()),
        )
        .unwrap();
        if let Err(e) = horizon_mod_package::Package::read(&package) {
            panic!("the starter mod: {e}");
        }
        let mods = installed(&game);
        assert_eq!(mods.len(), 1, "{mods:?}");
        assert_eq!(mods[0].unsupported, None);
        assert_eq!(status(&game), Status::Stale);
        let builder = Builder::start(game.clone());
        while !builder.ended() {
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
        let phase = builder.phase();
        if let Phase::Failed { why, log } = &phase {
            panic!("{why:?}\n{}", log.join("\n"));
        }
        assert_eq!(phase, Phase::Done);
        let Status::Ready(program) = status(&game) else {
            panic!("not ready");
        };
        assert!(
            folder(&game)
                .join("bin")
                .join(NATIVE_DIR)
                .join("hello/horizon-mod.toml")
                .is_file()
        );
        assert!(program.is_file());
    }
}
