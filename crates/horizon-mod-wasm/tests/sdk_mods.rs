//! The mods a Magnetite SDK makes load in the game: every `.hmod` in `MAGNETITE_SDK_MODS`, built
//! from the SDK's examples and templates by its own `cargo-horizon-mod` (`tools/magnetite_sdk.py
//! check`), linked as one group against `HORIZON_WASM_STD`, the std member the game ships, and
//! initialized.
#[path = "support/no_hooks.rs"]
mod no_hooks;
use horizon_mod_package::manifest::Package;
use horizon_mod_wasm::{WasmPackage, load};

#[test]
#[ignore = "needs MAGNETITE_SDK_MODS and HORIZON_WASM_STD, which tools/magnetite_sdk.py check sets"]
fn sdk_mods_load() {
    crate::test_stack::on_guest_stack(|| {
        let (Ok(folder), Ok(std)) = (
            std::env::var("MAGNETITE_SDK_MODS"),
            std::env::var("HORIZON_WASM_STD"),
        ) else {
            panic!("MAGNETITE_SDK_MODS and HORIZON_WASM_STD must be set");
        };
        let mut paths: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "hmod"))
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "no .hmod in {folder}");
        mod_api::__private::initialize().unwrap();
        let mut packages = Vec::new();
        let mut inventory = Vec::new();
        for path in &paths {
            let manifest = Package::read(path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .manifest;
            inventory.push(mod_api::PackageInfo::new(
                manifest.id.clone(),
                manifest.version.clone(),
                mod_api::PackageKind::Code,
                mod_api::Side::Both,
                vec![manifest.id.clone()],
                Vec::new(),
            ));
            packages.push(WasmPackage {
                module: Package::read_wasm(path)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display())),
                manifest,
            });
        }
        let loaded = load(&std::fs::read(&std).unwrap(), packages);
        assert!(loaded.refused.is_empty(), "{:?}", loaded.refused);
        assert_eq!(loaded.mods.len(), paths.len());
        loaded
            .initialize(&inventory)
            .expect("every SDK mod initializes");
        println!("{} SDK mods loaded: {paths:?}", paths.len());
    })
}

#[path = "../src/test_stack.rs"]
mod test_stack;
