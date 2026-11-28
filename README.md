# Magnetite

**Minecraft: Java Edition 26.3 in Rust on PC, Android and iOS, from one core.**

Magnetite is a fork of [Horizon](https://github.com/horizon-rust/horizon) that brings the desktop game, an Android
port and an iOS port together on a single shared Rust core, so a fix or a mod hook lands on every platform at once.

- **Magnetite**: Windows, macOS, Linux.
- **Magnetite Android** and **Magnetite iOS**: the same core with the `mobile` build profile, touch controls you can
  lay out yourself, and Microsoft and Ely.by sign-in inside the game.
- **Mods** in WebAssembly, Lua or native Rust, with the same hooks on every platform, and Magnetite's own
  [mod platform](https://github.com/izrikmizrik/magnetite-mods).

Work in progress: the merge plan and status are in [docs/unification/](docs/unification/plan.md). Licence: GNU LGPL
3.0 or later, as Horizon (see below).

## Download

Preview builds are on the [Releases](https://github.com/izrikmizrik/Magnetite/releases) page:

| Platform | File | How to install |
| --- | --- | --- |
| Windows (x86_64) | `Magnetite-<version>-windows-x86_64.zip` | Unzip and run `magnetite.exe` (includes `horizon-client.exe`, `horizon-ctl.exe` for CLI/MCP, and `horizon-wasm-std.wasm`). macOS and Linux build from source. |
| Android 9+ (arm64) | `Magnetite-<version>-android-arm64.apk` | Allow installs from unknown sources and open the file. Later builds install over it. |
| iOS 16+ | `Magnetite-<version>-ios-unsigned.ipa` | SideStore, AltStore or TrollStore. The launcher shows when the signature expires. |

Sign in with Microsoft (a code you type on any device), Ely.by, or play offline. On the first start the game
downloads its own files (about 530 MB); nothing else needs installing. Early versions may crash: the launcher's
"Share the log" sends the game's log.

## Project status

All three platforms build and run from the same `main` core:

- **Platforms & releases:** Windows x86_64 (`magnetite.exe` unified launcher + game, `horizon-client.exe`, and `horizon-ctl.exe` with MCP), Android 9+ (`arm64` APK, Vulkan-first with automatic OpenGL ES fallback), and iOS 16+ (`arm64` IPA with dedicated guest stack and landscape window handling). Release artifacts are built automatically by the `pc-windows`, `android-apk`, and `ios-ipa` workflows.
- **Graphics & performance:** half-precision (`f16`) anti-aliasing (FXAA, TAA, sharpening, MSAA resolve), SMAA presets, Qualcomm SGSR 1 and SGSR 2 (with Native mode), Arm ASR temporal upscaling (with Native mode), mobile TBDR optimizations (Frame Generation disabled on phones, MSAA `Clear` load ops, cached bind groups), plus LOD, networking, simulation, and storage optimizations.
- **Modding:** Content, WebAssembly (`horizon-wasm-std.wasm` bundled on PC, Android, and iOS), Lua (LuaJIT on PC/Android, interpreted on iOS), native Rust on PC, cross-platform microphone hook, and Magnetite's mod platform.
- **AI agent control & command building (PC MCP):** `horizon-ctl mcp` (also exposed as `game_*` by the launcher) supports Creative (unlimited placement & terraforming) and Survival (inventory-checked & consumed) command building (`build`), `#`-commented JSON build scripts in `builds/` with full pre-flight validation (`build_script`, `build_scripts`), named reusable blueprints with rotation/mirror/material remap/ground adaptation (`blueprint_save`, `blueprint_place`, `blueprint_list`, `blueprint_delete`), multi-step `build_undo`, terrain/block inspection (`terrain_map`, `search_blocks`), and detached freecam screenshots (`photo`) in both local and server worlds ([agent-control.md](docs/agent-control.md), [horizon-ctl-commands.md](docs/horizon-ctl-commands.md)).

## The launcher

The screen before the game, the same on every platform: upright on a phone, with a sidebar on a PC.

- **Accounts:** several kept at once; the account's plate picks one, the people button signs in another.
- **Profiles:** each with its own settings and touch layout, sharing the worlds, accounts and game files.
- **Mods:** the installed ones with a switch each, the mod platform, and installing a `.hmod` file from the device
  (on a PC also by dropping it on the window). A mod's page has its settings, its site and removing it; the settings
  appear once the game has started with the mod.
- **Settings:** graphics API (Vulkan or OpenGL ES on Android), frame rate limit, memory for mods, camera sensitivity,
  gyroscope, vibration, the camera cutout (Android), language, updates, data and cache; render resolution on a PC (on
  a phone it is the game's own Video Settings); on iOS, JIT and the time left until the app must be signed again.
- **Touch layout** on a phone: Edit HUD before the game starts.
- **Open the game folder** in the system's file manager, and **share the log**.

## Modding

Magnetite's modding is Horizon's with differences: its own mod platform, Lua, prebuilt native mods for phones,
and hooks added for porting mods such as Farmer's Delight and Create (load-time data transforms, crafting kinds
with remainders, the block entity tick's level, the used stack, `/reload` for mod tables, `copy_components`, mod
trades).

- [The modding guide](docs/magnetite/modding.en.md) ([по-русски](docs/magnetite/modding.md)): the kinds of mod and
  where each runs, hooks, Parts, the Host, the microphone, Lua, determinism, the phones' limits, publishing.
- [The function reference](docs/magnetite/modding-reference.en.md)
  ([по-русски](docs/magnetite/modding-reference.md)): all 763 hooks and 368 `Host` methods, one line each.

| Kind | PC | Android | iOS |
| --- | --- | --- | --- |
| Content (`assets/`, `data/`) | yes | yes | yes |
| WebAssembly | yes | yes | yes (interpreted without JIT) |
| Lua (LuaJIT) | yes | yes | yes (interpreted) |
| Native Rust | built by the launcher | prebuilt by the mod farm (planned) | with JIT (planned) |

### Lua mods

A Lua mod needs no build: scripts in `data/<id>/scripts/`, one line in `horizon-mod.toml`, and it runs on every
platform (LuaJIT; on iOS without its JIT compiler). `/reload` reads the scripts again.

```toml
[lua]
entry = "main.lua"
```

```lua
-- A global hook: one more pool in the dungeon chest.
horizon.on("loot_table_load", function(id, table)
  if id == "minecraft:chests/simple_dungeon" then
    table.pools[#table.pools + 1] = { rolls = 1,
      entries = { { type = "minecraft:item", name = "mymod:onion" } } }
  end
  return table
end)

-- A block's Part: an egg used on the skillet turns into a filled skillet.
horizon.block("mymod:skillet", {
  use_item_on = function(ctx)
    if ctx.stack and ctx.stack.id == "minecraft:egg" then
      ctx.used = { id = "mymod:skillet_with_egg", count = 1 }
      return "success"
    end
  end,
})
```

Lua has `loot_table_load`, `tags_updated`, `use_item_on` and `block_entity_tick` today, plus data transforms
(`horizon.data_transform`) and crafting kinds (`horizon.crafting_recipe`); more hooks will follow. A script's error
is logged with its file and line and the game goes on; a hook that keeps failing or runs too long is switched off
until `/reload` (limits in `config/horizon-lua.json`). The whole API is in the guide's
[Lua section](docs/magnetite/modding.en.md#lua-mods).

## Building

The workspace builds as Horizon's does ([build guide](docs/native-client.md#run-from-a-checkout)); the phones'
packaging is in `packaging/android` and `packaging/ios`, and the `pc-windows`, `android-apk`, and `ios-ipa` workflows
build the Windows zip, APK, and IPA (for a `v*` tag, onto its release). On PC, release binaries build with
`cargo build --locked --release -p horizon-game --bin magnetite --bin horizon-client` and
`cargo build --locked --release -p horizon-client-lib --features agent-control --bin horizon-ctl`. On Windows, LuaJIT
builds with `msvcbuild.bat`, so run Cargo from a Visual Studio developer prompt.

NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.

## Thanks

Magnetite stands on other people's work:

- **[Horizon](https://github.com/horizon-rust/horizon)**, founded by [Ludovic Marie](https://lu4ovic.com) and built by
  the Horizon Team and [its contributors](https://github.com/horizon-rust/horizon/graphs/contributors): the whole engine,
  rewritten from scratch in Rust. Magnetite's core is Horizon's.
- **[Horizon iOS](https://github.com/razlua/horizon-ios)** by razlua (Ferrite): the iOS port that showed the way, with
  sign-in inside the game, the touch controls and their editor, and keyboard, mouse and controller support on iPhone
  and iPad.
- **[Horizon Android](https://github.com/GoyDevv/Horizon-Android)** by GoyDevv and its contributors: the Android port,
  its launcher, touch layouts, gyro aiming and device integration.
- **[e4mc](https://e4mc.com/)** by [Skye](https://github.com/vgskye) ([the mod](https://github.com/vgskye/e4mc-minecraft-architectury)):
  open a world to friends from any connection with no port forwarding. Magnetite's e4mc builds use a native Rust port,
  [e4mc-for-rust](https://github.com/izrikmizrik/e4mc-for-rust), with e4mc's relays.
- **[Starling](https://github.com/starling-client/starling)** by Vasysik and its contributors: the touch layout Horizon
  adapted.

Code from the iOS and Android forks and from e4mc-for-rust keeps its MIT licence notices.

---

*The Horizon README follows.*

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/readme/title-dark.png">
    <img src="docs/media/readme/title-light.png" alt="Horizon" width="320">
  </picture>
</p>

<p align="center">
  <b>Minecraft: Java Edition 26.3, rewritten from scratch in Rust.</b><br>
  It opens your worlds, generates the same terrain and plays by the same rules, without Java.
</p>

<p align="center">
  <a href="https://playhorizon.dev/download"><img src="docs/media/readme/download-button.png" alt="Download the Horizon launcher for Windows, macOS and Linux" width="400"></a><br>
  <sub>You need your own copy of Minecraft: Java Edition.</sub>
</p>

<p align="center">
  <a href="https://playhorizon.dev/docs/install"><b>Install guide</b></a> ·
  <a href="https://playhorizon.dev/docs/"><b>Docs</b></a> ·
  <a href="https://playhorizon.dev/mods"><b>Mods</b></a> ·
  <a href="https://discord.gg/playhorizon"><b>Discord</b></a>
</p>

<p align="center">
  <img src="docs/media/readme/hero-lookout.webp" alt="A player's view from a wooden lookout over a village: a friend in diamond armour sneaks at the edge while a creeper flashes white behind her, another friend rides a horse between the houses below, and forest, snowy peaks and the sea run to the horizon" width="100%">
</p>

<p align="center">
  <img src="docs/media/readme/signs.webp" alt="Three wooden signs: 3.5x faster start than modded Java, 38 percent more FPS than Java with Sodium, and a mod API to port your mods to Rust" width="100%">
</p>

<p align="center">
  <sub>Against Java Edition with Sodium, Lithium, FerriteCore and ImmediatelyFast on a Ryzen 7 9800X3D with an RTX 5080. More computers on the <a href="https://playhorizon.dev/benchmarks">benchmarks page</a>.</sub>
</p>

<h2 align="center">What you get</h2>

- **Vanilla Minecraft:** survival, creative and hardcore in every dimension, with the same terrain, mobs, villagers and redstone. Your saves open as they are.
- **Multiplayer:** vanilla and Horizon servers, LAN, and invite codes for playing your world with friends. You can [host a server](https://playhorizon.dev/docs/hosting) too.
- **Mods:** Horizon's own mod system, with mods like zoom and a minimap, and shader packs. Browse the [catalogue](https://playhorizon.dev/mods) or [make a mod](https://playhorizon.dev/docs/make-a-mod).
- **Beyond vanilla:** terrain up to 1,024 chunks away, HDR, controller support, graphics presets and dynamic lights.

The dedicated server is measured too: in a four-thread server run, Horizon averaged 47.83 ms per tick with 50 bots while vanilla's watchdog stopped its server during warm-up. Horizon used 1.11 GB of RSS at 50 bots, and the full comparison against vanilla, Paper and Fabric + Lithium is in [the server benchmark](docs/performance/server-vs-vanilla.md). Paper is a separately optimized, feature-breaking server and is a reference point rather than a direct vanilla-compatible comparison.

<h2 align="center">What you need</h2>

- **Your own copy of Minecraft: Java Edition.** Horizon ships no Minecraft files. It builds them from the game you bought, so install version 26.3 and start it once.
- **Windows, macOS or Linux:** Windows on x64 or ARM64, macOS 12 or later, Linux on x86-64.

<h2 align="center">Made by the Horizon Team</h2>

<table align="center">
  <tr>
    <td align="center" width="140"><a href="https://github.com/kacpherek"><img src="https://github.com/kacpherek.png?size=160" width="80" alt="Kacper"><br><b>Kacper</b></a></td>
    <td align="center" width="140"><a href="https://github.com/Online5277"><img src="https://github.com/Online5277.png?size=160" width="80" alt="Cosmic"><br><b>Cosmic</b></a></td>
    <td align="center" width="140"><a href="https://github.com/levzzz5154"><img src="https://github.com/levzzz5154.png?size=160" width="80" alt="levzzz"><br><b>levzzz</b></a></td>
    <td align="center" width="140"><a href="https://github.com/rdbtCVS"><img src="https://github.com/rdbtCVS.png?size=160" width="80" alt="rdbt"><br><b>rdbt</b></a></td>
    <td align="center" width="140"><a href="https://github.com/dezer-x"><img src="https://github.com/dezer-x.png?size=160" width="80" alt="Anthony S"><br><b>Anthony S</b></a></td>
    <td align="center" width="140"><a href="https://github.com/NikitaMGrimm"><img src="https://github.com/NikitaMGrimm.png?size=160" width="80" alt="Nikita"><br><b>Nikita</b></a></td>
    <td align="center" width="140"><a href="https://github.com/ludovic111"><img src="https://github.com/ludovic111.png?size=160" width="80" alt="Ludovic Marie"><br><b>Ludovic Marie</b></a><br><sub>Founder</sub></td>
  </tr>
</table>

<p align="center">
  <sub>and everyone who has contributed</sub><br><br>
  <a href="https://github.com/horizon-rust/horizon/graphs/contributors"><img src="https://contrib.rocks/image?repo=horizon-rust/horizon&max=72&columns=12" alt="Everyone who has contributed to Horizon"></a>
</p>

<p align="center">
  <a href="https://blacksmith.sh"><img src="docs/media/readme/blacksmith.png" alt="CI powered by Blacksmith" width="280"></a>
</p>

<p align="center">
  <a href="docs/native-client.md#run-from-a-checkout"><b>Build guide</b></a> ·
  <a href="CONTRIBUTING.md"><b>Contributing</b></a> ·
  <a href="GOVERNANCE.md"><b>Governance</b></a> ·
  <a href="https://github.com/sponsors/ludovic111"><b>Sponsor</b></a>
</p>

<sub>Horizon is released under the [GNU LGPL, version 3 or later](LICENSE), for the project's original work. Code merged before the move from MIT stays available under the [MIT licence](LICENSES/MIT.txt). Dependencies keep their own licences, see the [notices](THIRD_PARTY_NOTICES.md). Founded by [Ludovic Marie](https://lu4ovic.com) and built by the Horizon Team and [its contributors](https://github.com/horizon-rust/horizon/graphs/contributors). You can support it on [GitHub Sponsors](https://github.com/sponsors/ludovic111).</sub>

<sub>NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT. Minecraft is a trademark of Mojang Synergies AB; its code and assets belong to Mojang and Microsoft under the [Minecraft EULA](https://www.minecraft.net/en-us/eula).</sub>
