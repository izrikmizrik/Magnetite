# Архитектура и структура репозитория Magnetite (Horizon)

Документ описывает ключевые модули, крейты, конвейер рендеринга, систему сглаживания/апскейла (включая MSAA 4x, FSR 2/3/4), интерфейс настроек, локализацию и сторонние компоненты клиента Magnetite (Minecraft 26.3 на Rust + `wgpu`).

---

## 1. Организация workspace и основные крейты

### Корневые файлы
- `Cargo.toml` — конфигурация Cargo workspace, зависимости и секция `[patch.crates-io]` (подключает локальные патчи `naga`, `wgpu-hal`, `winit`, `libmimalloc-sys`).
- `THIRD_PARTY_NOTICES.md` — лицензионные уведомления для сторонних зависимостей, шейдеров (AMD FidelityFX MIT, Arm ASR, SGSR) и локальных форков (`naga`, `wgpu-hal`).
- `tools/addresses.json` — белый список разрешённых внешних сетевых хостов с привязкой к конкретным исходным файлам (проверяется скриптом `tools/check_addresses.py`).
- `tools/check_layers.py` — проверка архитектурных границ зависимостей между крейтами workspace.

### Основные крейты (`crates/`)
- **`horizon-hdr`** (`crates/horizon-hdr/`)
  - Изолированный крейт с разрешённым `unsafe`-кодом для низкоуровневого взаимодействия с графическими API (`wgpu-hal`, `ash`, Windows/Vulkan FFI).
  - `src/lib.rs`: открытие Vulkan-устройства (`open_vulkan_device`) с запросом расширений (`VK_EXT_hdr_metadata`, `VK_KHR_cooperative_matrix`, `VK_EXT_shader_float8`), управление HDR-метаданными и экспериментальными фичами `wgpu`.
  - `src/fsr4.rs`: динамический загрузчик и Vulkan-мост AMD FidelityFX SDK v2.4.0 (`libloading`, вызов `ffxCreateContext`, `ffxQuery` с выбором старшего доступного `4.x`-провайдера, `ffxOverrideVersion`, `ffxDispatch`, `ffxDestroyContext`) и Vulkan pipeline-барьеры, согласованные с `wgpu_hal::vulkan`.

- **`horizon-client-render`** (`crates/horizon-client-render/`)
  - Клиентский рендерер и UI-подсистема (`#![forbid(unsafe_code)]`, прямой `unsafe` запрещён; все небезопасные вызовы вынесены в `horizon-hdr`).
  - Отвечает за настройку поверхности/GPU, постобработку мира, сглаживание, апскейл, экраны настроек и виджеты.

- **`horizon-client`** (`crates/horizon-client/`)
  - Верхнеуровневый клиент: цикл кадра, управление настройками (`options.txt` / `horizon_options.txt`), игровой чат, загрузка ресурсов и локализаций (`assets/horizon/lang/*.json`).

- **`horizon-client-core`** (`crates/horizon-client-core/`)
  - Базовые примитивы текста (`text.rs`) и локализации (`lang.rs`: `lang::get`, `lang::tr`, формат `%s` / `%%`), используемые рендером и UI.

- **`horizon-addresses`** (`crates/horizon-addresses/`)
  - Хранилище и контроль адресов/директорий игры, синхронизированное с `tools/addresses.json`.

- **`horizon-assets`**, **`horizon-game`**, **`horizon-official`**
  - Управление ассетами/ресурсами, сборка игрового клиента и официальный лаунчер/точка входа.

---

## 2. Подсистема графики, постобработки и сглаживания (`crates/horizon-client-render/src/`)

### Настройки графики и устойчивость к сбоям (`graphics.rs`)
- `Graphics` — хранит параметры рендеринга: `fxaa`, `smaa`, `smaa_quality`, `taa`, `temporal` (`Temporal`), `sgsr1`, `msaa4x`, `upscaling` (`Upscaling`), `half_precision`, `hdr`, `api`, `present_mode`, и др.
- `Temporal` — выбор временного сглаживания/апскейла:
  - `Taa`, `Sgsr2`, `ArmAsr` — доступны на всех платформах;
  - `Fsr2`, `Fsr3`, `Fsr4` — доступны **только на ПК** (`Temporal::supported_on_platform()` возвращает `false` на `android`/`ios`; `Temporal::parse()` игнорирует их на мобильных).
- Механизм безопасного отключения при ошибках:
  - `AA_LAST_FAILURE`, `AA_DISABLE_PENDING`, `antialiasing_failed(method, reason)`, `last_antialiasing_failure()`, `take_antialiasing_disable()`, `clear_last_antialiasing_failure()`.
  - `Graphics::disable_antialiasing(&mut self) -> bool` — сбрасывает `fxaa`, `smaa`, `taa`, `sgsr1`, `msaa4x` и возвращает `upscaling` в `Upscaling::Native`, не допуская аварийного завершения игры при ошибке инициализации или пересборки пайплайна.

### Инициализация GPU и постобработка (`gfx/`)
- `gfx/surface_setup.rs`: создание `wgpu::Instance`/`Adapter`/`Device`; для `Backend::Vulkan` вызывает `horizon_hdr::open_vulkan_device` (в том числе вне фичи `hdr`), чтобы запрашивать Vulkan-расширения, нужные FSR 4 и HDR.
- `gfx.rs`: оркестрация мирового рендера и пайплайнов (`fs_solid_msaa`, выбор пост-обработки `set_world_post`), перехват паник/ошибок сборки шейдеров/пайплайнов через `smaa::caught` без падения клиента.
- `gfx/world_post.rs`: центральный узел постобработки (`Post`), управляющий разрешением рендера (`UpscaleFrame`), полуточностью (`set_half`), переключением/диспатчем проходов:
  - **FXAA** (`fxaa: Result<RenderPipeline, String>`);
  - **SMAA** (`gfx/smaa.rs`);
  - **TAA** (`taa_pipeline`, стандартный темпоральный проход);
  - **SGSR 1** (`gfx/sgsr2.rs` / `sgsr1` однопроходный пространственный апскейл);
  - **SGSR 2** (`gfx/sgsr2.rs`);
  - **Arm ASR** (`gfx/arm_asr.rs` / `arm_asr.wgsl`, включая общий helper `Camera::device_to_view_depth`);
  - **FSR 2** (`gfx/fsr2.rs` / `gfx/fsr2.wgsl`, только ПК) — 12-tap Lanczos2-реконструкция, 3x3 YCoCg clipping, HDR-инвариантность по яркости;
  - **FSR 3** (`gfx/fsr3.rs` / `gfx/fsr3.wgsl`, только ПК) — реализация на базе FidelityFX FSR 3.1.6 с 4-кадровой историей яркости (`luma_history`), оценкой нестабильности (`luma_instability`), Lanczos2 и обработкой разокклюзий;
  - **FSR 4** (`gfx/fsr4.rs` / `gfx/fsr4_prep.wgsl`, только ПК) — подготовка входных буферов (глубина, motion vectors) в WGSL + диспатч через `horizon_hdr::fsr4` (последняя ветка FSR 4 из SDK v2.4.0 / провайдер `4.x`, например 4.1.2).
  - При ошибке любого прохода в `Post::prepare`, `Post::resolve_taa`, `Post::finish`, `set_half` вызывается `antialiasing_failed(...)`, выставляется флаг автоотключения, а рендер безопасно рисует кадр напрямую без краша.
- `gfx/msaa.rs` (+ `msaa_tests.rs`):
  - `Passes::new` и `Passes::fit` обёрнуты в `smaa::caught` и возвращают `Result<_, String>`, а при сбое вызывается `Msaa::fail_build` и `antialiasing_failed("4x MSAA", ...)`.

### Исправление вылета 4x MSAA (`third_party/naga`)
- **Причина вылета** (по дампам/логам `amdvlk64.dll + 0x02b1e4f8` в `vkCreateGraphicsPipelines`): `naga` (30.0.1) генерировал SPIR-V переменную ввода/вывода для `@builtin(sample_mask)` (`BuiltIn::SampleMask`) как скаляр `u32`, нарушая правило Vulkan `VUID-SampleMask-SampleMask-04359` (переменная `SampleMask` обязана быть массивом `OpTypeArray <elem> 1`).
- **Исправление** (`third_party/naga/src/back/spv/mod.rs`, `writer.rs`):
  - Добавлен тип `LocalType::SampleMaskArray { element }` и карта `Writer::sample_mask_vars`.
  - Входные/выходные переменные `BuiltIn::SampleMask` теперь объявляются как 1-элементный массив `OpTypeArray`, а чтение/запись в `load_io_with_f16_polyfill` и `store_io_with_f16_polyfill` индексируется по нулевому элементу через `OpAccessChain`.

### Загрузка FSR 4 и лицензирование (`fsr4_download.rs`)
- **Почему DLL FSR 4 не хранятся в репозитории**: клиент распространяется под **LGPL-3.0-or-later**, тогда как бинарные библиотеки FSR 4 (`amd_fidelityfx_loader_vk.dll`, `amd_fidelityfx_upscaler_vk.dll`) из AMD FidelityFX SDK v2.4.0 распространяются как проприетарные бинарники без совместимости с LGPL-перераспространением (в отличие от WGSL-шейдеров FSR 2 / FSR 3.1 под MIT).
- **`crates/horizon-client-render/src/fsr4_download.rs`** (только ПК):
  - Скачивает `amd_fidelityfx_loader_vk.dll` и `amd_fidelityfx_upscaler_vk.dll` с официальных URL `raw.githubusercontent.com` (ветка/тег SDK `v2.4.0`, прописан в `tools/addresses.json`) в `<game_home>/fsr4/`.
  - **Загрузка выполняется строго по нажатию кнопки пользователем** (`start_download()`), атомарно через `.part`-файл с проверкой заголовка PE (`MZ`).
  - Предоставляет `status() -> Fsr4DownloadStatus` (`NotInstalled`, `Downloading { percent }`, `Installed`, `Failed(String)`, `Unsupported`) для отображения состояния в UI.

---

## 3. Интерфейс настроек и обработка ошибок в клиенте

### Стили, оболочка экрана и выпадающие списки
- `crates/horizon-client-render/src/graphics_style.rs`:
  - Базовые размеры и примитивы темы (`ROW`, `CONTROL_W`, `CONTROL_H`, `INSET`, `well`, `panel`, `fill`, `ring`, `cycler`, `slider`, `button`, `scrolling_label`).
  - Добавлены примитивы для выпадающих списков: `dropdown`, `dropdown_panel`, `dropdown_item`.
- `crates/horizon-client-render/src/settings_shell.rs` (+ `settings_shell/tests.rs`):
  - Обобщённая оболочка экранов настроек (`Shell<S: Screen>`, треит `Screen`, поиск, прокрутка, фокус клавиатуры и геймпада через `crate::widgets::*`, Undo/Apply/Done, нижняя панель описания `draw_dock`).
  - Поддержка `Value::Dropdown` (`DropdownOption { label, description }`), открытого оверлея `OpenDropdown`, выбора мышью и клавиатурой (`ArrowUp`/`ArrowDown`/`Enter`/`Space`), закрытия `Escape` (только закрывает список, не выходя из экрана) и предпросмотра описания наведённого/выбранного пункта в `draw_dock`.

### Экран графики (`crates/horizon-client-render/src/graphics_ui.rs`)
- `H::Antialiasing` использует `Value::Dropdown` со списком всех доступных режимов (`Antialiasing::available`): `Off`, `FXAA`, `SMAA`, `TAA`, `SGSR 1`, `SGSR 2`, `Arm ASR`, на ПК дополнительно `FSR 2`, `FSR 3`, `FSR 4`, а при поддержке MSAA — `4x MSAA`.
- `H::Fsr4Download` (только ПК) — кнопка «Скачать компоненты необходимые FSR 4» под выбором сглаживания; показывает текущий статус/прогресс/ошибку загрузки и запускает `fsr4_download::start_download()`.
- При активной ошибке конкретного метода (`antialiasing_failure`) или после автоотключения (`last_antialiasing_failure`) строка сглаживания выводит причину сбоя.

### Связь с игровым циклом, сохранением и чатом (`crates/horizon-client/src/game/interface/`)
- `render_settings.rs`:
  - `handle_antialiasing_failure()` вызывается в `follow_frame()`, при ошибке `rebuild_renderer()` (например, для MSAA) и в конце `apply_ui_settings()`.
  - При получении сигнала об ошибке сбрасывает `settings.horizon` через `disable_antialiasing()`, сохраняет `horizon_options.txt`, синхронизирует рендерер и выводит красное системное сообщение в чат через `local_chat_line` (если игрок находится в мире).
- `options.rs`: сериализация/парсинг `horizon_options.txt`, сохранение `temporal` с учётом `supported_on_platform()`.

### Локализация (`crates/horizon-client/assets/horizon/lang/`)
- `en_us.json` и `ru_ru.json` — все строки интерфейса сглаживания, описаний апскейлеров (включая FSR 2, FSR 3, FSR 4), кнопки загрузки компонентов FSR 4 («Скачать компоненты необходимые FSR 4» / «Download required FSR 4 components») и сообщений об отключении сглаживания при ошибке.
