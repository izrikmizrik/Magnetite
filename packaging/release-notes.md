Выпуск Magnetite для ПК (Windows x86_64), Android и iOS.
Magnetite release for PC (Windows x86_64), Android, and iOS.

## Что внутри / What's inside

- **Обновлённый дизайн лаунчера:** тёмная тема Magnetic Field, фирменная иконка бренда, адаптивная сетка для широких и полноэкранных окон и быстрый запуск выбранного профиля.
  **Redesigned launcher:** Magnetic Field dark theme, brand mark integration, responsive fullscreen layout, and quick-launch profile dock.
- **ПК (Windows x86_64):** архив с единым лаунчером-игрой `magnetite.exe`, отдельным клиентом `horizon-client.exe`, CLI/MCP-утилитой `horizon-ctl.exe` и `horizon-wasm-std.wasm`.
  **PC (Windows x86_64):** zip bundle with `magnetite.exe` (unified launcher + game), `horizon-client.exe`, `horizon-ctl.exe` (CLI/MCP), and `horizon-wasm-std.wasm`.
- **Графика и производительность:** антиалиасинг в half-precision (`f16`: FXAA, TAA, sharpening, MSAA resolve), SMAA, апскейлеры Qualcomm SGSR 1 / SGSR 2 и Arm ASR (с режимом Native), оптимизации рендера, LOD, сети, симуляции, хранения и мобильных GPU.
  **Graphics & performance:** half-precision (`f16`) anti-aliasing (FXAA, TAA, sharpening, MSAA resolve), SMAA, Qualcomm SGSR 1 / SGSR 2 and Arm ASR upscalers (with Native mode), plus render, LOD, networking, simulation, storage, and mobile GPU optimizations.
- **ИИ-строительство в ПК MCP:** командная постройка (`build`), JSON-скрипты в `builds/` с `#`-комментариями и полной предварительной проверкой (`build_script`), библиотека шаблонов (`blueprint_*`), карта высот `terrain_map`, `build_undo` и свободная камера `photo` — в креативе без лимитов и в выживании по инвентарю (локально и на серверах).
  **PC MCP command building:** `build`, `#`-commented JSON scripts in `builds/` with full pre-flight validation (`build_script`), reusable blueprints (`blueprint_*`), `terrain_map`, `build_undo`, and detached `photo` camera — unlimited in Creative and inventory-limited in Survival (local and servers).
- **Вход и файлы игры:** через Microsoft (по коду), Ely.by или офлайн; при первом запуске игра сама скачивает свои файлы (около 530 МБ).
  **Sign-in & game files:** Microsoft device code, Ely.by, or offline; the first start downloads the game's files (about 530 MB).
- **Лаунчер, сенсор и моды:** аккаунты, профили со своими настройками и тач-раскладкой, выбор графики (Vulkan / OpenGL ES на Android), моды (контентные, WebAssembly с `horizon-wasm-std.wasm` на всех платформах и Lua). Гайд: `docs/magnetite/modding.md` (`docs/magnetite/modding.en.md`).
  **Launcher, touch & mods:** accounts, profiles with per-profile settings and touch layouts, graphics selection (Vulkan / OpenGL ES on Android), mods (content, WebAssembly with bundled `horizon-wasm-std.wasm` on all platforms, and Lua). Guide: `docs/magnetite/modding.en.md`.

## Установка / Installing

- **Windows (`Magnetite-*-windows-x86_64.zip`):** распакуйте архив и запустите `magnetite.exe` (или `horizon-client.exe` / `horizon-ctl.exe`).
  Unzip the archive and run `magnetite.exe` (or `horizon-client.exe` / `horizon-ctl.exe`).
- **Android (`Magnetite-*-android-arm64.apk`, Android 9+, arm64):** разрешите установку из неизвестных источников и откройте файл. Сборка подписана тестовым ключом проекта: следующие сборки ставятся поверх.
  Allow installs from unknown sources and open the file. The build is signed with the project's test key; later builds install over it.
- **iOS (`Magnetite-*-ios-unsigned.ipa`, iOS 16+):** ставится через SideStore, AltStore или TrollStore. Срок подписи показан в лаунчере.
  Install through SideStore, AltStore or TrollStore. The launcher shows when the signature expires.

Журнал игры можно отправить прямо из лаунчера («Поделиться журналом»).
The launcher's "Share the log" sends the game's log if needed.
