# Magnetite SDK for WebAssembly mods

Make mods for Magnetite (Minecraft: Java Edition 26.3 in Rust, on PC, Android and iOS) in Rust, built to
one `mod.wasm` that runs everywhere. This folder has everything but Rust itself.

| | |
| --- | --- |
| `bin/cargo-horizon-mod` | the mod tool: makes, builds and checks mods; run from here it uses this SDK |
| `api/` | the mod API (`horizon-mod-api`), ready to build against, no game source needed |
| `examples/` | `greeter` (code + a new block), `welcome` (server only), `hover-tooltip` (client only) |
| `docs/` | `sdk.en.md` (start here), the modding guide, the reference of every hook, server mods |
| `horizon-wasm-std.wasm` | the std library the game links every wasm mod against (the game ships it too) |
| `magnetite-sdk.toml` | which game build this SDK is for |

## Start in three commands

You need [rustup](https://rustup.rs). The first build installs the pinned Rust toolchain by itself.

```sh
bin/cargo-horizon-mod new ../my-mod --template wasm   # or wasm-server, wasm-client
cd ../my-mod
<sdk>/bin/cargo-horizon-mod build --wasm              # -> target/horizon-mod/my_mod.hmod
```

Copy the `.hmod` into the game folder's `horizon-mods/` and add the line `mod.my_mod:true` to
`horizon-mods.txt` there. The full walk-through is `docs/sdk.en.md`.

---

# Magnetite SDK для WebAssembly-модов

Моды для Magnetite (Minecraft: Java Edition 26.3 на Rust для ПК, Android и iOS) на Rust: один `mod.wasm`
работает везде. В этой папке есть всё, кроме самого Rust.

| | |
| --- | --- |
| `bin/cargo-horizon-mod` | инструмент: создаёт, собирает и проверяет моды; запущенный отсюда, берёт этот SDK |
| `api/` | API модов (`horizon-mod-api`), готовый к сборке, исходники игры не нужны |
| `examples/` | `greeter` (код + новый блок), `welcome` (только сервер), `hover-tooltip` (только клиент) |
| `docs/` | `sdk.md` (начните отсюда), гайд по моддингу, справочник всех хуков, серверные моды |
| `horizon-wasm-std.wasm` | стандартная библиотека, с которой игра связывает каждый wasm-мод (есть и в игре) |
| `magnetite-sdk.toml` | для какой сборки игры этот SDK |

## Начать за три команды

Нужен [rustup](https://rustup.rs). Первая сборка сама поставит закреплённую версию Rust.

```sh
bin/cargo-horizon-mod new ../my-mod --template wasm   # или wasm-server, wasm-client
cd ../my-mod
<sdk>/bin/cargo-horizon-mod build --wasm              # -> target/horizon-mod/my_mod.hmod
```

Положите `.hmod` в папку `horizon-mods/` игры и добавьте строку `mod.my_mod:true` в `horizon-mods.txt`
там же. Подробно — `docs/sdk.md`.
