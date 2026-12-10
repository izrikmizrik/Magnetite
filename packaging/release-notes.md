Выпуск Magnetite 1.0.1 для ПК (Windows x86_64), Android и iOS.
Magnetite 1.0.1 release for PC (Windows x86_64), Android, and iOS.

## Что нового в 1.0.1 (с v1.0.0)

- **Свой сервер из лаунчера:** страница «Серверы» создаёт и запускает сервер на этом компьютере, показывает игроков, файлы (со встроенным редактором) и журнал действий.
- **Веб-панель сервера** и **отдельное окно панели** (`magnetite-panel.exe`, без браузера): обзор, игроки, мир, консоль, файлы, нагрузка, резервные копии, журнал. Кнопка «Открыть веб-панель» сама запускает выключенный сервер. Занятый порт панели — панель берёт следующий свободный.
- **Настройки сервера в трёх видах:** простой (по-русски: название, короткое объяснение, совет), ключи (`раздел.ключ` = значение) и файл `server.toml` в редакторе. Владелец сервера меняет любые настройки, включая ИИ-ассистента: провайдер, модель, базовую ссылку и ключ API (ключ хранится на сервере и обратно не показывается).
- **ИИ на сервере (эксперимент):** ассистент в панели, который управляет сервером через инструменты (опасные действия ждут подтверждения), API для модов (`ask_ai`), фото мира, стройка через API с отменой; **ИИ-игрок** — виртуальный игрок с физикой обычного игрока: ходит, копает, строит, ставит столбы, спасается от падений, огня и лавы, бьёт и отступает.
- **Стройка без лагов:** большие постройки ставятся по регионам, без ограничения на чанки и блоки; отмена собирается вне тика.
- **Трассированный свет (эксперимент):** сервер считает освещение лучами от солнца и факелов (на CPU или видеокарте) и присылает его клиентам Magnetite, которые подкрашивают им блоки.
- **Видеокарта на сервере (эксперимент, AMD HIP):** генерация чанков (шум, плотность, водоносные слои) бит в бит как на CPU, заранее по движению игроков; CPU — запасной путь.
- **Контент от сервера:** сервер присылает игрокам свои ресурс-паки, 3D-модели (glTF) на сущностях и подписанные WebAssembly-моды; у каждого сервера свой профиль с его модами. Решение — за игроком (настройка «Моды от серверов»).
- **API сервера:** именованные токены с ролями, MCP по HTTP, файловый API.
- **Гайд по серверным модам** (`docs/magnetite/server-mods.md`).

### Установка
- **Windows (`Magnetite-*-windows-x86_64.zip`):** распакуйте архив и запустите `magnetite.exe`. Сервер: `horizon-server.exe`, его окно панели: `magnetite-panel.exe` (нужен WebView2, он есть в Windows 10/11).
- **Android (`Magnetite-*-android-arm64.apk`, Android 9+, arm64):** разрешите установку из неизвестных источников и откройте файл. Ставится поверх 1.0.0.
- **iOS (`Magnetite-*-ios-unsigned.ipa`, iOS 16+):** через SideStore, AltStore или TrollStore.

Журнал игры можно отправить прямо из лаунчера («Поделиться журналом»).

---

## What's New in 1.0.1 (since v1.0.0)

- **Your own server from the launcher:** the Servers page creates and runs a server on this computer, with its players, files (built-in text editor) and action journal.
- **Server web panel** and **a panel window of its own** (`magnetite-panel.exe`, no browser): overview, players, world, console, files, load, backups, journal. "Open web panel" starts a server that is off. A taken panel port moves the panel to the next free one.
- **Server settings in three views:** plain (a name, a short explanation and a tip, translated), keys (`section.key` = value), and `server.toml` in an editor. The owner may change every setting, the AI assistant's provider, model, base URL and API key included (the key stays on the server and is never shown back).
- **AI on the server (experiment):** a panel assistant that runs the server through tools (destructive ones wait for approval), a mod API (`ask_ai`), world photos, builds through the API with undo; an **AI player** with a player's physics that walks, mines, builds, pillars up, clutches falls, escapes fire and lava, and fights with hit-and-run.
- **Lag-free builds:** big builds go region by region with no chunk or block limit; undo is merged off the tick.
- **Traced light (experiment):** the server traces light from the sun and torches (CPU or GPU) and sends it to Magnetite clients, which tint blocks with it.
- **GPU on the server (experiment, AMD HIP):** chunk generation (noise, density, aquifers) bit for bit with the CPU, ahead of players' movement; the CPU is the fallback.
- **Server content:** a server sends its resource packs, glTF models on entities and signed WebAssembly mods; each server gets a profile with its mods. Players decide ("Mods from servers").
- **Server API:** named tokens with roles, MCP over HTTP, a files API.
- **Server mods guide** (`docs/magnetite/server-mods.md`).

### Installation
- **Windows (`Magnetite-*-windows-x86_64.zip`):** unzip and run `magnetite.exe`. The server is `horizon-server.exe`; its panel window is `magnetite-panel.exe` (needs WebView2, part of Windows 10/11).
- **Android (`Magnetite-*-android-arm64.apk`, Android 9+, arm64):** allow installs from unknown sources and open the APK. Installs over 1.0.0.
- **iOS (`Magnetite-*-ios-unsigned.ipa`, iOS 16+):** install through SideStore, AltStore, or TrollStore.

The launcher's "Share the log" sends the game's log if needed.
