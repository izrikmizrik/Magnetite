# Magnetite SDK: как начать

Magnetite SDK — архив со всем, что нужно для WebAssembly-модов Magnetite: инструмент
`cargo horizon-mod`, API модов, шаблоны, примеры и документация. Исходники игры и интернет для SDK не
нужны: мод собирается против папки `api/` из архива. English: [sdk.en.md](sdk.en.md).

WebAssembly-мод — основной вид модов Magnetite: код на Rust собирается в один `mod.wasm`, который
игра запускает в песочнице на ПК, Android и iOS. Что умеют моды и как они устроены — в
[гайде по моддингу](modding.md), все хуки — в [справочнике](modding-reference.md), моды-плагины для
сервера — в [гайде по серверным модам](server-mods.md).

## 1. Скачать

На странице релиза Magnetite, рядом с игрой, лежат:

| Файл | Для чего |
| --- | --- |
| `Magnetite-SDK-<версия>-windows-x86_64.zip` | Windows |
| `Magnetite-SDK-<версия>-linux-x86_64.zip` | Linux |

Берите SDK той же версии, что и игра: мод собирается под конкретную сборку игры (см. раздел 7).

Распакуйте архив куда угодно. Внутри:

```text
Magnetite-SDK-<версия>-<ОС>/
├── magnetite-sdk.toml        # для какой сборки игры этот SDK
├── README.md
├── bin/cargo-horizon-mod     # инструмент (.exe на Windows)
├── api/                      # API модов с уже сгенерированным кодом
├── horizon-wasm-std.wasm     # std, с которой игра связывает wasm-моды
├── examples/                 # greeter, welcome, hover-tooltip
└── docs/                     # этот гайд, гайд по моддингу, справочник
```

Ещё нужен [rustup](https://rustup.rs) (на Windows — с инструментами сборки MSVC, как предлагает
установщик). Нужную версию Rust с `rust-src` первая сборка поставит сама.

## 2. Создать мод

```sh
<SDK>/bin/cargo-horizon-mod new my-mod --template wasm
```

Инструмент, запущенный из `bin/` SDK, сам находит свой SDK. Можно указать его явно:
`--sdk <папка SDK>` или переменной `MAGNETITE_SDK`. Если положить `bin/` в `PATH`, работает и
`cargo horizon-mod new …`.

| Шаблон | Сторона (`side`) | Что внутри |
| --- | --- | --- |
| `wasm` | `both` — сервер и каждый игрок | приветствие игрока при входе |
| `wasm-server` | `server` — только сервер, игрокам ставить не нужно | команда `/<id>` и отложенная задача |
| `wasm-client` | `client` — только у игрока | своя подсказка для предметов в чате |

Получится папка:

```text
my-mod/
├── Cargo.toml          # horizon-mod-api по пути к api/ SDK и закреплённая сборка
├── Cargo.lock          # версии зависимостей, как у игры
├── horizon-mod.toml    # манифест: id, имя, версия, сторона
├── src/lib.rs          # код мода
├── assets/  data/      # ресурсы и данные (блоки, рецепты, переводы)
```

`id` мода берётся из имени папки (`my-mod` → `my_mod`). Редактор с rust-analyzer сразу видит API: это
обычная зависимость по пути.

## 3. Написать код

Мод — это тип, который реализует нужные ему методы `mod_api::Hooks`. Каждый метод — один момент
игры (вход игрока, сломанный блок, команда, тик…):

```rust
use mod_api::{self, Hooks, PlayerLoggedInEvent, ServerHost, Text};

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        if let Some(player) = host.player(event.player) {
            let _ = player.tell(host, Text::literal(format!("Привет, {}!", event.name)));
        }
    }
}
```

Найти хук по слову: раздел «Хуки» в [справочнике](modding-reference.md). Части (`BlockPart`,
`ItemPart`…), настройки, команды, сеть — в [гайде по моддингу](modding.md).

## 4. Собрать

```sh
cd my-mod
<SDK>/bin/cargo-horizon-mod build --wasm
```

Инструмент собирает `mod.wasm` закреплённым Rust, записывает в `horizon-mod.toml` таблицу `[wasm]`
(хеш и версию Rust — руками её не трогают) и упаковывает `target/horizon-mod/my_mod.hmod`.

Проверить пакет теми же правилами, что и площадка модов:

```sh
<SDK>/bin/cargo-horizon-mod check target/horizon-mod/my_mod.hmod
```

## 5. Поставить в игру

1. Откройте папку игры (в лаунчере: меню ⋮ инстанса → **Открыть папку**).
2. Положите `my_mod.hmod` в `horizon-mods/` (создайте папку, если её нет).
3. В `horizon-mods.txt` рядом с `options.txt` добавьте строку `mod.my_mod:true`.
4. Запустите игру. Мод виден на экране «Моды»; если игра его отклонила, там же красным написано почему.

Серверный мод (`side = "server"`) кладётся так же, но в папку сервера: см.
[серверные моды](server-mods.md#4-установка-на-сервер).

## 6. Примеры

В `examples/` три готовых мода, каждый собирается той же командой `build --wasm`:

| Пример | Что показывает |
| --- | --- |
| `greeter` | код и контент в одном моде: новый блок «Светящийся аметист» (модель, рецепт, лут, перевод) и приветствие при входе |
| `welcome` | серверный мод: команды, права оператора, отложенные задачи, сообщения всем |
| `hover-tooltip` | клиентский мод: рисование своей подсказки в интерфейсе |

## 7. Версии игры

SDK сделан для одной сборки игры: она записана в `magnetite-sdk.toml` (`build`) и в `Cargo.toml` мода
(`[package.metadata.horizon] sdk`). Все wasm-моды одной игры связываются с её `horizon-wasm-std.wasm`,
поэтому должны быть собраны тем же Rust (`toolchain` в `magnetite-sdk.toml`). Мод под другую версию
игра отклонит и назовёт причину.

Перейти на новую версию Magnetite: скачайте её SDK, в `Cargo.toml` мода поменяйте путь
`horizon-mod-api` на `api/crates/horizon-mod-api` нового SDK и `sdk` — на его `build`, удалите
`Cargo.lock` (или скопируйте `api/Cargo.lock` нового SDK) и пересоберите.

## 8. Собрать SDK самому

Из репозитория Magnetite одной командой (нужны Python 3.11+, Git и Rust):

```sh
python3 tools/magnetite_sdk.py build dist/Magnetite-SDK --version 1.0.1 --zip dist/Magnetite-SDK.zip
python3 tools/magnetite_sdk.py check dist/Magnetite-SDK   # собрать примеры и шаблоны и загрузить их
```

На Windows перед этим задайте `PYTHONUTF8=1`, если в пути есть не-ASCII символы. В релизы SDK кладёт
workflow `.github/workflows/sdk.yml`.
