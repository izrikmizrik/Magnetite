//! Magnetite for PC: the launcher window first (sign-in, profiles, mods, settings), then the game
//! in the same process, as the phones do (`horizon_client::boot`). The game's own files come as on
//! a phone: downloaded once the player signs in, into Magnetite's folder in the platform's data
//! folder, so nothing else needs installing. `horizon-client` stays the plain game executable that
//! a launcher starts with arguments.
//!
//! [`run`] is the whole program, for `magnetite.exe` (no mods built in) and for the program a
//! native build makes with the player's native mods (`horizon_client::native_build`).

#[allow(unsafe_code)]
mod pick;

use horizon_client::native_build;

/// The native mods' entries a program was built with.
pub type Entries = fn() -> Vec<mod_api::ModEntry>;

/// Magnetite with the native mods `entries` and their inventory `built` compiled in (none for
/// `magnetite.exe`). Started with [`native_build::GAME_ARG`] first, it is the game alone, with
/// the arguments the launcher gave after it.
pub fn run(entries: Entries, built: &'static [mod_api::__private::native::BuiltMod]) {
    horizon_guest_stack::prepare_main();
    // The game compiles WebAssembly mods in a child process that is this executable again.
    horizon_mod_host::exit_if_compile_child();
    native_build::set_build(horizon_mod_host::GAME_BUILD_ID);
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(native_build::GAME_ARG) {
        let startup = horizon_client::entry::prepare_with_args(args.collect());
        horizon_mod_host::main_with(entries(), &[], built, startup);
        return;
    }
    let root = horizon_client::logging::data_dir().join("magnetite");
    // The game folder holds what the player sees (saves, options, mods, logs, profiles); the
    // account and the session file sit beside it, the download's staging in a folder of its own.
    let game_dir = root.join("game");
    let resources = game_dir.join("resources");
    let support = root.join("account");
    let work = root.join("setup");
    for dir in [&game_dir, &support, &work] {
        if let Err(error) = std::fs::create_dir_all(dir) {
            eprintln!("Magnetite: cannot make {}: {error}", dir.display());
            std::process::exit(1);
        }
    }
    let game = game_dir.clone();
    let config = horizon_client::boot::BootConfig {
        game_dir,
        resources: resources.clone(),
        work: work.clone(),
        session_dir: support.clone(),
        secrets: Box::new(horizon_account::FileStore::new(
            support.join("account.json"),
        )),
        open_link,
        keep_awake: |_| {},
        install: horizon_client::boot::installer_from_build(resources, work),
        start: Box::new(move |args: Vec<String>| {
            // A program without native mods plays a native build of them when there is one.
            if built.is_empty()
                && let Some(program) = native_build::ready(&game)
            {
                native_build::hand_over(&program, &args);
            }
            let startup = horizon_client::entry::prepare_with_args(args);
            horizon_mod_host::main_with(entries(), &[], built, startup);
        }),
        language: sys_locale::get_locale(),
        launcher: true,
        phone: false,
        set_orientation: horizon_client::boot::no_orientation,
        share_log,
        open_folder,
        signature_expires: None,
        pick_file: pick::pick,
        picked_file: pick::picked,
        set_cutout: None,
        jit: None,
    };
    if let Err(error) = horizon_client::boot::run(config) {
        eprintln!("Magnetite: the boot loop stopped: {error}");
        std::process::exit(1);
    }
}

/// A link in the system's browser.
fn open_link(url: &str) {
    if let Err(error) = horizon_client::desktop::open_uri(url) {
        log::warn!("Magnetite: the link did not open: {error}");
    }
}

/// The log, on a PC: the file itself, in the system's handler for text, to read or attach.
fn share_log(path: &std::path::Path, _text: &str) {
    if let Err(error) = horizon_client::desktop::open_path(path) {
        log::warn!("Magnetite: the log did not open: {error}");
    }
}

/// The game folder in the system's file manager.
fn open_folder(path: &std::path::Path) -> bool {
    horizon_client::desktop::open_path(path)
        .inspect_err(|error| log::warn!("Magnetite: the game folder did not open: {error}"))
        .is_ok()
}
