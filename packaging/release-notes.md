Выпуск Magnetite 1.0.0 для ПК (Windows x86_64), Android и iOS.
Magnetite 1.0.0 release for PC (Windows x86_64), Android, and iOS.

## Что нового в 1.0.0 (с v0.1.2)

- **Новый дизайн лаунчера (Magnetic Field):** тёмная обсидиановая палитра с индиго-акцентом, обновлённый сайдбар с фирменным знаком **M**, карточкой аккаунта, индикатором статуса и счётчиком активных модов.
- **Исправлена вёрстка на широких экранах и в полноэкранном режиме:** центрированный интерфейс до `1120 dp` без пустой правой половины, полноширинный разделитель шапки, Hero-блок с водяным знаком и панелью быстрого запуска, 2-колоночная Bento-сетка на Главной и адаптивные 2–3-колоночные сетки для Модов, Профилей, Настроек и Аккаунтов.
- **Графика, апскейлеры и сглаживание (ПК):** добавлены **AMD FSR 2, FSR 3 и FSR 4** (с загрузчиком ресурсов), выпадающий список сглаживания (AA) с безопасным откатом, исправлен краш **4x MSAA** и стабилизирован raw Vulkan dispatch в FSR 4.
- **Иконки и брендинг:** новые фирменные иконки Magnetite для всех платформ (отдельно для релизных и CI/dev-сборок), а также знак бренда внутри лаунчера.
- **Сборка и релизы:** полноценные релизы для `v1.0.0+` (без `Pre-release`), автоматическая нумерация dev-сборок от следующего патча и ускоренная сборка для ПК и iOS.
- **Основа движка:** единый лаунчер-игра `magnetite.exe`, `horizon-client.exe`, CLI/MCP `horizon-ctl.exe`, вход через Microsoft / Ely.by / офлайн, профили с изолированными настройками и моды (контентные, WebAssembly с `horizon-wasm-std.wasm` и Lua).

### Установка
- **Windows (`Magnetite-*-windows-x86_64.zip`):** распакуйте архив и запустите `magnetite.exe` (или `horizon-client.exe` / `horizon-ctl.exe`).
- **Android (`Magnetite-*-android-arm64.apk`, Android 9+, arm64):** разрешите установку из неизвестных источников и откройте файл. Сборка подписана тестовым ключом проекта: следующие сборки ставятся поверх.
- **iOS (`Magnetite-*-ios-unsigned.ipa`, iOS 16+):** ставится через SideStore, AltStore или TrollStore. Срок подписи показан в лаунчере.

Журнал игры можно отправить прямо из лаунчера («Поделиться журналом»).

---

## What's New in 1.0.0 (since v0.1.2)

- **New Magnetic Field launcher design:** deep obsidian palette with an indigo accent, refreshed sidebar featuring the **M** brand mark, account card with status indicator, and active mod count badge.
- **Fixed wide-screen and fullscreen layouts:** centered layout scaling up to `1120 dp` (eliminating the empty right-hand void), full-width header dividers, Home Hero card with brand watermark and launch dock, 2-column Bento grid, and responsive 2–3 column grids across Mods, Profiles, Settings, and Accounts.
- **Graphics, upscalers & AA (PC):** added **AMD FSR 2, FSR 3, and FSR 4** (including asset downloader), anti-aliasing dropdown with safe fallback, fixed the **4x MSAA** crash, and stabilized raw Vulkan dispatch in FSR 4.
- **Icons & branding:** new Magnetite icons across all platforms with distinct release and CI/dev variants, plus the vector brand mark inside the launcher.
- **Build & releases:** full GitHub Releases for `v1.0.0+` (no longer marked pre-release), automatic next-patch versioning for dev builds, and faster PC/iOS builds.
- **Core features:** unified `magnetite.exe`, standalone `horizon-client.exe`, `horizon-ctl.exe` (CLI/MCP), Microsoft / Ely.by / offline sign-in, isolated profiles, and mods (content, WebAssembly with bundled `horizon-wasm-std.wasm`, and Lua).

### Installation
- **Windows (`Magnetite-*-windows-x86_64.zip`):** unzip the archive and run `magnetite.exe` (or `horizon-client.exe` / `horizon-ctl.exe`).
- **Android (`Magnetite-*-android-arm64.apk`, Android 9+, arm64):** allow installs from unknown sources and open the APK. Signed with the project's test key; later builds install over it.
- **iOS (`Magnetite-*-ios-unsigned.ipa`, iOS 16+):** install through SideStore, AltStore, or TrollStore. The launcher shows when the signature expires.

The launcher's "Share the log" sends the game's log if needed.
