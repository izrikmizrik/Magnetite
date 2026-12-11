//! A Magnetite SDK unpacked on disk (`docs/magnetite/sdk.md`): the mod API's source with its
//! generated code in `api/`, this tool in `bin/`, the templates' examples and the docs, with
//! `magnetite-sdk.toml` at its root naming the game build it is for. A mod made with `new --sdk`
//! (or by the tool from an SDK's `bin/`) names `api/crates/horizon-mod-api` by path and builds
//! against it: nothing is fetched and no release signature is read, as for the game's own fixtures
//! in a checkout.
use std::fs;
use std::path::{Path, PathBuf};

/// The file at an SDK's root that marks it as one.
pub(crate) const MARKER: &str = "magnetite-sdk.toml";
/// The folder in an SDK holding the API source.
pub(crate) const API: &str = "api";
/// The API crate in the API source.
pub(crate) const API_CRATE: &str = "crates/horizon-mod-api";
/// The variable naming an SDK when neither `--sdk` nor the tool's own folder does.
pub(crate) const ENV: &str = "MAGNETITE_SDK";

/// An SDK's root and what its marker says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalSdk {
    pub(crate) root: PathBuf,
    /// The game's full commit sha: the pin a mod made from this SDK carries.
    pub(crate) build: String,
    /// The Magnetite release the SDK comes with.
    pub(crate) magnetite: String,
}

impl LocalSdk {
    /// The SDK at `root`, whose marker must name a full commit sha.
    pub(crate) fn read(root: &Path) -> Result<Self, String> {
        let path = root.join(MARKER);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let table: toml::Table = text
            .parse()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let field = |name: &str| {
            table
                .get(name)
                .and_then(toml::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("{}: no `{name}`", path.display()))
        };
        let build = field("build")?;
        if !horizon_mod_package::manifest::revision(&build) {
            return Err(format!(
                "{}: build `{build}` is not a full commit sha",
                path.display()
            ));
        }
        let api = root.join(API).join(API_CRATE).join("Cargo.toml");
        if !api.is_file() {
            return Err(format!("{} has no {}", root.display(), api.display()));
        }
        Ok(Self {
            root: dunce::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?,
            build,
            magnetite: field("magnetite")?,
        })
    }

    /// The API crate's folder.
    pub(crate) fn api_crate(&self) -> PathBuf {
        self.root.join(API).join(API_CRATE)
    }

    /// The path a project at `project` names the API crate by: relative when the project lies in
    /// the SDK (its examples), else absolute; `/`-separated either way.
    pub(crate) fn dependency_path(&self, project: &Path) -> String {
        let api = self.api_crate();
        let relative = project
            .strip_prefix(&self.root)
            .ok()
            .map(|inside| {
                let up = inside.components().count();
                let mut path = PathBuf::new();
                for _ in 0..up {
                    path.push("..");
                }
                path.join(API).join(API_CRATE)
            })
            .unwrap_or(api);
        relative.to_string_lossy().replace('\\', "/")
    }
}

/// The SDK a new mod is made from: `--sdk`'s folder, else `MAGNETITE_SDK`'s, else the one this
/// tool runs from (`<sdk>/bin/cargo-horizon-mod`); `None` when no such folder is an SDK, and the
/// mod then pins a published build as before.
pub(crate) fn find(explicit: Option<&str>) -> Result<Option<LocalSdk>, String> {
    if let Some(root) = explicit {
        return LocalSdk::read(Path::new(root)).map(Some);
    }
    if let Some(root) = std::env::var_os(ENV).filter(|v| !v.is_empty()) {
        return LocalSdk::read(Path::new(&root)).map(Some);
    }
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent()?.parent().map(Path::to_path_buf));
    Ok(own
        .filter(|root| root.join(MARKER).is_file())
        .and_then(|root| LocalSdk::read(&root).ok()))
}

/// The SDK whose API source `api_root` (a workspace root holding `crates/horizon-mod-api`) is.
pub(crate) fn owning(api_root: &Path) -> Option<&Path> {
    api_root.parent().filter(|root| {
        api_root.file_name().is_some_and(|n| n == API) && root.join(MARKER).is_file()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const BUILD: &str = "0123456789abcdef0123456789abcdef01234567";

    pub(crate) fn fake_sdk(root: &Path) {
        fs::create_dir_all(root.join(API).join(API_CRATE)).unwrap();
        fs::write(
            root.join(API).join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"crates/horizon-mod-api\"]\n",
        )
        .unwrap();
        fs::write(
            root.join(API).join(API_CRATE).join("Cargo.toml"),
            "[package]\nname = \"horizon-mod-api\"\n",
        )
        .unwrap();
        fs::write(root.join(API).join("Cargo.lock"), "version = 4\n").unwrap();
        fs::write(
            root.join(MARKER),
            format!("magnetite = \"1.0.1\"\ngame = \"26.3\"\nbuild = \"{BUILD}\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn an_sdk_is_read_from_its_marker_and_names_its_api_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Magnetite-SDK");
        fake_sdk(&root);
        let sdk = LocalSdk::read(&root).unwrap();
        assert_eq!(
            (sdk.build.as_str(), sdk.magnetite.as_str()),
            (BUILD, "1.0.1")
        );
        // An example inside the SDK names it relatively, so the SDK can move.
        assert_eq!(
            sdk.dependency_path(&sdk.root.join("examples").join("greeter")),
            "../../api/crates/horizon-mod-api"
        );
        // A mod anywhere else names it absolutely.
        let away = dir.path().join("mods").join("greeter");
        let named = sdk.dependency_path(&away);
        assert!(
            named.ends_with("Magnetite-SDK/api/crates/horizon-mod-api"),
            "{named}"
        );
        assert!(!named.contains('\\'), "{named}");
        assert_eq!(owning(&sdk.root.join(API)), Some(sdk.root.as_path()));
        assert_eq!(owning(&sdk.root), None);
    }

    #[test]
    fn a_folder_without_a_full_build_or_the_api_is_no_sdk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sdk");
        fake_sdk(&root);
        fs::write(root.join(MARKER), "magnetite = \"1\"\nbuild = \"abc\"\n").unwrap();
        assert!(
            LocalSdk::read(&root)
                .unwrap_err()
                .contains("full commit sha")
        );
        fake_sdk(&root);
        fs::remove_dir_all(root.join(API)).unwrap();
        assert!(LocalSdk::read(&root).unwrap_err().contains("has no"));
        assert!(find(Some(dir.path().join("none").to_str().unwrap())).is_err());
    }
}
