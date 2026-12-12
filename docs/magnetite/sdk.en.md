# Magnetite SDK: getting started

The Magnetite SDK is an archive with everything WebAssembly mods for Magnetite need: the `cargo horizon-mod`
tool, the mod API, templates, examples and docs. It needs neither the game's source nor a network
connection: a mod builds against the archive's `api/` folder. По-русски: [sdk.md](sdk.md).

A WebAssembly mod is Magnetite's main kind of mod: Rust built to one `mod.wasm`, which the game runs in a
sandbox on PC, Android and iOS. What mods can do and how they work: the [modding guide](modding.en.md);
every hook: the [reference](modding-reference.en.md); plugin-like server mods: [server mods](server-mods.md)
(Russian).

## 1. Download

The Magnetite release page has, beside the game:

| File | For |
| --- | --- |
| `Magnetite-SDK-<version>-windows-x86_64.zip` | Windows |
| `Magnetite-SDK-<version>-linux-x86_64.zip` | Linux |

Take the SDK of the game's own version: a mod is built for one game build (section 7).

Unpack it anywhere. Inside:

```text
Magnetite-SDK-<version>-<os>/
├── magnetite-sdk.toml        # the game build this SDK is for
├── README.md
├── bin/cargo-horizon-mod     # the tool (.exe on Windows)
├── api/                      # the mod API with its generated code
├── horizon-wasm-std.wasm     # the std the game links wasm mods against
├── examples/                 # greeter, welcome, hover-tooltip
└── docs/                     # this guide, the modding guide, the reference
```

You also need [rustup](https://rustup.rs) (on Windows with the MSVC build tools its installer offers). The
first build installs the pinned Rust with `rust-src` by itself.

## 2. Make a mod

```sh
<SDK>/bin/cargo-horizon-mod new my-mod --template wasm
```

Run from an SDK's `bin/`, the tool finds its SDK. Name one yourself with `--sdk <SDK folder>` or the
`MAGNETITE_SDK` variable. With `bin/` on your `PATH`, `cargo horizon-mod new …` works too.

| Template | Side (`side`) | What it has |
| --- | --- | --- |
| `wasm` | `both`: the server and every player | greets a player who joins |
| `wasm-server` | `server`: the server only, players need nothing | a `/<id>` command and a scheduled task |
| `wasm-client` | `client`: the player's game only | its own tooltip for item links in the chat |

You get:

```text
my-mod/
├── Cargo.toml          # horizon-mod-api by path to the SDK's api/, and the pinned build
├── Cargo.lock          # dependency versions, the game's
├── horizon-mod.toml    # the manifest: id, name, version, side
├── src/lib.rs          # the mod's code
├── assets/  data/      # resources and data (blocks, recipes, translations)
```

The mod id comes from the folder name (`my-mod` → `my_mod`). An editor with rust-analyzer sees the API at
once: it is a plain path dependency.

## 3. Write the code

A mod is a type implementing the methods of `mod_api::Hooks` it needs. Each method is one moment in the game
(a player joins, a block breaks, a command, a tick…):

```rust
use mod_api::{self, Hooks, PlayerLoggedInEvent, ServerHost, Text};

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        if let Some(player) = host.player(event.player) {
            let _ = player.tell(host, Text::literal(format!("Hello, {}!", event.name)));
        }
    }
}
```

Find a hook by a word in the [reference](modding-reference.en.md)'s hook list. Parts (`BlockPart`,
`ItemPart`…), settings, commands and networking: the [modding guide](modding.en.md).

## 4. Build

```sh
cd my-mod
<SDK>/bin/cargo-horizon-mod build --wasm
```

The tool builds `mod.wasm` with the pinned Rust, writes the `[wasm]` table into `horizon-mod.toml` (its hash
and Rust version: never edit it by hand) and packs `target/horizon-mod/my_mod.hmod`.

Check the package by the rules the mod registry applies:

```sh
<SDK>/bin/cargo-horizon-mod check target/horizon-mod/my_mod.hmod
```

## 5. Install it

1. Open the game folder (in the launcher: the instance's ⋮ menu → **Open folder**).
2. Put `my_mod.hmod` into `horizon-mods/` (make the folder if it is missing).
3. Add the line `mod.my_mod:true` to `horizon-mods.txt` beside `options.txt`.
4. Start the game. The Mods screen lists the mod; if the game refused it, the reason is there in red.

A server mod (`side = "server"`) goes the same way into the server's folder: see
[server mods](server-mods.md#4-установка-на-сервер).

## 6. Examples

`examples/` has three finished mods; each builds with the same `build --wasm`:

| Example | Shows |
| --- | --- |
| `greeter` | code and content in one mod: a new Glowing Amethyst block (model, recipe, loot, translations) and a greeting on join |
| `welcome` | a server mod: commands, operator permissions, scheduled tasks, broadcasts |
| `hover-tooltip` | a client mod: drawing its own tooltip in the interface |

## 7. Game versions

An SDK is made for one game build, named in `magnetite-sdk.toml` (`build`) and in the mod's `Cargo.toml`
(`[package.metadata.horizon] sdk`). Every wasm mod of a game is linked with that game's
`horizon-wasm-std.wasm`, so it must be built by the same Rust (`toolchain` in `magnetite-sdk.toml`). The game
refuses a mod built for another version and says why.

To move to a new Magnetite version: download its SDK, point `horizon-mod-api` in the mod's `Cargo.toml` at
the new SDK's `api/crates/horizon-mod-api` and `sdk` at its `build`, delete `Cargo.lock` (or copy the new
SDK's `api/Cargo.lock`), and build again.

## 8. Build the SDK yourself

From the Magnetite repository, in one command (Python 3.11+, Git and Rust):

```sh
python3 tools/magnetite_sdk.py build dist/Magnetite-SDK --version 1.0.1 --zip dist/Magnetite-SDK.zip
python3 tools/magnetite_sdk.py check dist/Magnetite-SDK   # build the examples and templates, then load them
```

On Windows set `PYTHONUTF8=1` first when a path has characters outside ASCII. The
`.github/workflows/sdk.yml` workflow puts the SDK into releases.
