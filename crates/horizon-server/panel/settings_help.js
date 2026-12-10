"use strict";
// What the Settings page's plain view shows for each setting of server.toml: a plain name, a line on what it
// does and, where one helps, a tip; in English and Russian. `def` is the value when the file doesn't set it
// (the section isn't written while it is all defaults), `choices` the values a list offers. A setting not here
// still shows, under its own name.

const SETTINGS_HELP = {
  sections: {
    server: { en: "Server", ru: "Сервер" },
    world: { en: "World", ru: "Мир" },
    properties: { en: "Vanilla settings", ru: "Ванильные настройки" },
    engine: { en: "Game program", ru: "Программа игры" },
    backups: { en: "Backups", ru: "Резервные копии" },
    updates: { en: "Updates", ru: "Обновления" },
    panel: { en: "Web panel", ru: "Веб-панель" },
    api: { en: "Control API", ru: "Управляющий API" },
    transfer: { en: "Proxy handover", ru: "Передача через прокси" },
    discord: { en: "Discord", ru: "Discord" },
    anticheat: { en: "Anticheat", ru: "Античит" },
    gpu: { en: "GPU", ru: "Видеокарта" },
    entities: { en: "Mobs", ru: "Мобы" },
    combat: { en: "Combat", ru: "Бой" },
    ai: { en: "Assistant", ru: "Ассистент" },
    missing_mods: { en: "Missing mods", ru: "Пропавшие моды" },
  },
  keys: {
    "server.motd": {
      en: ["Description", "The line under the server's name in the server list.", "Colour codes with § work, as in vanilla."],
      ru: ["Описание", "Строка под названием сервера в списке серверов.", "Цветовые коды через § работают, как в ванилле."],
    },
    "server.port": {
      en: ["Port", "The port players connect to.", "25565 is the default: players then type the address alone."],
      ru: ["Порт", "Порт, к которому подключаются игроки.", "25565 — стандартный: тогда игрокам хватает одного адреса без порта."],
    },
    "server.bind": {
      en: ["Listen address", "Empty listens on every address; or only on the one written here.", ""],
      ru: ["Адрес", "Пусто — сервер слушает все адреса компьютера; или только указанный.", ""],
    },
    "server.max_players": {
      en: ["Player limit", "How many players can be online at once.", ""],
      ru: ["Лимит игроков", "Сколько игроков может быть онлайн одновременно.", ""],
    },
    "server.online_mode": {
      en: ["Check accounts", "Players must have a real Minecraft account.", "Off, anyone joins under any name: keep the whitelist on then."],
      ru: ["Проверять аккаунты", "Игроки должны войти с настоящим аккаунтом Minecraft.", "Если выключить, любой войдёт под любым ником — тогда держите белый список включённым."],
    },
    "server.whitelist": {
      en: ["Whitelist", "Only players on the list and operators can join.", ""],
      ru: ["Белый список", "Заходить могут только игроки из списка и операторы.", ""],
    },
    "server.enforce_whitelist": {
      en: ["Kick off the list", "Players taken off the whitelist are kicked at once.", ""],
      ru: ["Выгонять вычеркнутых", "Игрока, которого убрали из белого списка, сразу выкидывает с сервера.", ""],
    },
    "server.view_distance": {
      en: ["View distance", "Chunks sent around each player.", "Each step up costs a lot of memory and network: 8–12 suits most servers."],
      ru: ["Дальность прорисовки", "Сколько чанков вокруг игрока ему отправляется.", "Каждый шаг вверх заметно добавляет памяти и трафика: обычно хватает 8–12."],
    },
    "server.simulation_distance": {
      en: ["Simulation distance", "Chunks around each player where mobs, crops and redstone run.", "Lower it first when the server lags."],
      ru: ["Дальность симуляции", "Сколько чанков вокруг игрока живут: мобы, посевы, редстоун.", "Если сервер лагает, уменьшайте сначала её."],
    },
    "server.max_view_distance": {
      en: ["Far view (saved chunks)", "Past the view distance, chunks already saved are sent too, up to this far. 0 is off.", "Nothing new is generated for it, so it is cheap for the server."],
      ru: ["Дальний обзор (сохранённые чанки)", "За дальностью прорисовки отправляются уже сохранённые чанки, до этой дальности. 0 — выключено.", "Новые чанки для этого не генерируются, поэтому серверу это дёшево."],
    },
    "server.max_viewed_loaded_chunks": {
      en: ["Mod view: chunks per player", "Chunks a mod may keep loaded for one player in another dimension.", ""],
      ru: ["Обзор модов: чанков на игрока", "Сколько чанков мод может держать загруженными для одного игрока в другом измерении.", ""],
    },
    "server.max_viewed_ticking_chunks": {
      en: ["Mod view: live chunks per player", "Of those, how many are simulated.", ""],
      ru: ["Обзор модов: живых чанков на игрока", "Сколько из них симулируется.", ""],
    },
    "server.max_viewed_loaded_chunks_per_level": {
      en: ["Mod view: chunks per dimension", "The same, for all players together in one dimension.", ""],
      ru: ["Обзор модов: чанков на измерение", "То же для всех игроков вместе в одном измерении.", ""],
    },
    "server.max_viewed_ticking_chunks_per_level": {
      en: ["Mod view: live chunks per dimension", "Simulated, for all players together in one dimension.", ""],
      ru: ["Обзор модов: живых чанков на измерение", "Симулируемых, для всех игроков вместе в одном измерении.", ""],
    },
    "server.admin_feedback_to_ops": {
      en: ["Operators see commands", "Operators see each other's commands in chat.", ""],
      ru: ["Операторы видят команды", "Операторы видят в чате команды друг друга.", ""],
    },
    "server.accept_older_clients": {
      en: ["Older clients", "26.2 clients can join too; their packets are translated.", ""],
      ru: ["Старые клиенты", "Пускать клиенты 26.2; их пакеты переводятся.", ""],
    },
    "world.name": {
      en: ["World folder", "The folder the world is kept in.", "A new name starts a new world; the old one stays."],
      ru: ["Папка мира", "Папка, в которой хранится мир.", "Новое имя — новый мир; старый остаётся на месте."],
    },
    "world.seed": {
      en: ["Seed", "Empty gives a random one on the first start.", "Only works before the world is made."],
      ru: ["Сид", "Пусто — случайный при первом запуске.", "Действует только до создания мира."],
    },
    "world.game_mode": {
      en: ["Game mode", "The mode new players get.", ""],
      ru: ["Режим игры", "Режим, который получают новые игроки.", ""],
      choices: {
        survival: { en: "Survival", ru: "Выживание" },
        creative: { en: "Creative", ru: "Творческий" },
        adventure: { en: "Adventure", ru: "Приключение" },
        spectator: { en: "Spectator", ru: "Наблюдатель" },
      },
    },
    "world.difficulty": {
      en: ["Difficulty", "How hard the mobs and hunger are.", ""],
      ru: ["Сложность", "Насколько опасны мобы и голод.", ""],
      choices: {
        peaceful: { en: "Peaceful", ru: "Мирная" },
        easy: { en: "Easy", ru: "Лёгкая" },
        normal: { en: "Normal", ru: "Нормальная" },
        hard: { en: "Hard", ru: "Сложная" },
      },
    },
    "world.hardcore": {
      en: ["Hardcore", "One life: a player who dies becomes a spectator.", ""],
      ru: ["Хардкор", "Одна жизнь: погибший игрок становится наблюдателем.", ""],
    },
    "properties.spawn-protection": {
      en: ["Spawn protection", "Blocks round the spawn only operators can change.", "0 turns it off."],
      ru: ["Защита спавна", "Радиус в блоках вокруг спавна, где строить могут только операторы.", "0 — выключено."],
    },
    "properties.force-gamemode": {
      en: ["Force game mode", "Every player gets the server's game mode when joining.", ""],
      ru: ["Принудительный режим", "Каждый игрок при входе получает режим сервера.", ""],
    },
    "properties.pvp": {
      en: ["PvP", "Players can hurt each other.", ""],
      ru: ["PvP", "Игроки могут наносить урон друг другу.", ""],
    },
    "properties.allow-flight": {
      en: ["Allow flight", "Don't kick players who fly in survival (mods, jetpacks).", ""],
      ru: ["Разрешить полёт", "Не выкидывать игроков за полёт в выживании (моды, джетпаки).", ""],
    },
    "properties.spawn-monsters": {
      en: ["Monsters", "Hostile mobs spawn.", ""],
      ru: ["Монстры", "Враждебные мобы появляются.", ""],
    },
    "engine.path": {
      en: ["Game program", "The game program the server runs. Empty: the one beside horizon-server.", ""],
      ru: ["Программа игры", "Какую программу игры запускает сервер. Пусто — ту, что лежит рядом с horizon-server.", ""],
    },
    "engine.resources": {
      en: ["Game files", "The prepared game files. Empty: resources/ here, else the usual places.", ""],
      ru: ["Файлы игры", "Подготовленные файлы игры. Пусто — папка resources/ здесь, иначе обычные места.", ""],
    },
    "engine.restart_on_crash": {
      en: ["Restart after a crash", "Start the game again when it crashes.", ""],
      ru: ["Перезапуск после краша", "Снова запускать игру, если она упала.", ""],
    },
    "engine.low_memory": {
      en: ["Save memory", "About 60 MB less when idle, for about 1 % more tick time.", ""],
      ru: ["Экономия памяти", "Примерно на 60 МБ меньше в простое ценой ~1 % времени тика.", ""],
    },
    "engine.parallel_tick": {
      en: ["Parallel tick", "The server tick shares its work among helper threads.", "An experiment: try it on a busy server, watch the Load page."],
      ru: ["Параллельный тик", "Работа тика сервера делится между вспомогательными потоками.", "Эксперимент: включайте на нагруженном сервере и смотрите страницу «Load»."],
    },
    "backups.every": {
      en: ["Backup every", "How often a backup is made while the server runs: 30m, 6h, 1d…", "\"0\" turns automatic backups off."],
      ru: ["Копия каждые", "Как часто делается копия, пока сервер работает: 30m, 6h, 1d…", "«0» выключает автоматические копии."],
    },
    "backups.keep": {
      en: ["Backups kept", "Automatic backups kept; the oldest go first.", "Backups made by hand are never deleted."],
      ru: ["Хранить копий", "Сколько автоматических копий хранить; старые удаляются первыми.", "Копии, сделанные вручную, не удаляются никогда."],
    },
    "updates.keep": {
      en: ["Releases kept", "Other releases kept besides the one in use and the one to roll back to.", ""],
      ru: ["Хранить версий", "Сколько ещё версий хранить, кроме текущей и той, на которую можно откатиться.", ""],
    },
    "panel.bind": {
      en: ["Panel address", "Where the web panel listens. Empty turns it off.", "Keep it on 127.0.0.1 or a tailnet address (100.x)."],
      ru: ["Адрес панели", "Где слушает веб-панель. Пусто — панель выключена.", "Держите её на 127.0.0.1 или адресе tailnet (100.x)."],
    },
    "panel.allow_public": {
      en: ["Open to any address", "Lets the panel listen on any address.", "Never put the panel on the open internet."],
      ru: ["Любой адрес", "Разрешает панели слушать любой адрес.", "Никогда не выставляйте панель в открытый интернет."],
    },
    "api.bind": {
      en: ["API address", "Empty: a free port on 127.0.0.1.", ""],
      ru: ["Адрес API", "Пусто — свободный порт на 127.0.0.1.", ""],
    },
    "api.token": {
      en: ["API token", "16 characters or more; empty makes a new random one at every start.", ""],
      ru: ["Токен API", "16 символов или больше; пусто — новый случайный при каждом запуске.", ""],
    },
    "api.allow_public": {
      en: ["API on any address", "The token is then all that guards the server.", ""],
      ru: ["API на любом адресе", "Тогда сервер защищает только токен.", ""],
    },
    "transfer.enabled": {
      en: ["Take players from a proxy", "Accept a proxy's handover requests.", "Needs Velocity forwarding (forwarding.secret)."],
      ru: ["Принимать игроков от прокси", "Принимать запросы прокси на передачу игроков.", "Нужна пересылка Velocity (forwarding.secret)."],
    },
    "transfer.expect_seconds": {
      en: ["Wait for a player", "Seconds an announced player is waited for.", ""],
      ru: ["Ждать игрока", "Сколько секунд ждать объявленного игрока.", ""],
    },
    "transfer.max_expect_seconds": {
      en: ["Longest wait asked", "The longest wait the proxy may ask for, seconds.", ""],
      ru: ["Самое долгое ожидание", "Самое долгое ожидание, которое может попросить прокси, в секундах.", ""],
    },
    "transfer.max_expected": {
      en: ["Players waited for", "Players waited for at once.", ""],
      ru: ["Ожидаемых игроков", "Сколько игроков можно ждать одновременно.", ""],
    },
    "transfer.max_freeze_seconds": {
      en: ["Longest freeze", "Seconds a player stays frozen while handed over.", ""],
      ru: ["Самая долгая заморозка", "Сколько секунд игрок может быть заморожен при передаче.", ""],
    },
    "transfer.max_hold_seconds": {
      en: ["Longest hold", "Seconds an arriving player is held before being dropped.", ""],
      ru: ["Самое долгое удержание", "Сколько секунд держать прибывающего игрока, прежде чем отключить.", ""],
    },
    "transfer.stop_wait_seconds": {
      en: ["Wait on stop", "A stop with players on waits this long for the proxy to move them (0–60).", ""],
      ru: ["Ожидание при остановке", "При остановке с игроками ждать столько секунд, пока прокси их переведёт (0–60).", ""],
    },
    "discord.webhook": {
      en: ["Webhook", "The Discord channel's webhook address. Empty is off.", "A secret: anyone with it can post in the channel."],
      ru: ["Вебхук", "Адрес вебхука канала Discord. Пусто — выключено.", "Это секрет: любой, у кого он есть, может писать в канал."],
    },
    "discord.enabled": {
      en: ["Post to Discord", "Off pauses posting and keeps the webhook.", ""],
      ru: ["Писать в Discord", "Выключение ставит на паузу и сохраняет вебхук.", ""],
    },
    "anticheat.enabled": {
      en: ["Anticheat", "Horizon's anticheat. Off, only vanilla's checks run.", ""],
      ru: ["Античит", "Античит Horizon. Выключен — работают только ванильные проверки.", ""],
    },
    "anticheat.alerts": {
      en: ["Alerts to operators", "Online operators are told in chat; the console always is.", ""],
      ru: ["Оповещать операторов", "Операторы онлайн видят оповещения в чате; в консоль они пишутся всегда.", ""],
    },
    "anticheat.alert_level": {
      en: ["Alert level", "The operator level that sees alerts.", ""],
      ru: ["Уровень оповещений", "С какого уровня оператора видны оповещения.", ""],
    },
    "anticheat.log": {
      en: ["Log file", "Every flag, one line each.", ""],
      ru: ["Файл журнала", "Каждое срабатывание, по строке.", ""],
    },
    "anticheat.strikes": {
      en: ["Strikes file", "Where kicks counted towards a ban are kept.", ""],
      ru: ["Файл нарушений", "Где хранятся кики, которые считаются до бана.", ""],
    },
    "gpu.enabled": {
      en: ["Terrain on the GPU", "Computes terrain ahead of the players on an AMD GPU. The same world block for block.", "An experiment: needs an AMD card with HIP."],
      ru: ["Рельеф на видеокарте", "Считает рельеф заранее, впереди игроков, на видеокарте AMD. Мир тот же блок в блок.", "Эксперимент: нужна карта AMD с HIP."],
      def: false,
    },
    "gpu.ram_mb": {
      en: ["GPU answers memory", "MB of RAM its answers computed ahead may take. 0: 5 % of the server's memory.", ""],
      ru: ["Память под ответы", "Сколько МБ памяти могут занимать заранее посчитанные ответы. 0 — 5 % памяти сервера.", ""],
      def: 0,
    },
    "gpu.lead_seconds": {
      en: ["Look ahead", "How far ahead of a moving player it computes, seconds (1–60). 0: the game's 10.", "Less holds less memory and catches fewer chunks."],
      ru: ["Запас вперёд", "На сколько секунд вперёд движущегося игрока считать (1–60). 0 — 10, как в игре.", "Меньше — меньше памяти, но и меньше чанков успевает."],
      def: 0,
    },
    "entities.villager_lobotomize": {
      en: ["Idle stuck villagers", "Villagers that can't move skip their brain; they still trade.", "Cuts the lag of big trading halls. Not vanilla."],
      ru: ["Усыплять застрявших жителей", "Жители, которые не могут двигаться, не думают; торговать продолжают.", "Снимает лаги больших торговых залов. Не как в ванилле."],
      def: false,
    },
    "entities.villager_lobotomize_check_interval": {
      en: ["Recheck every", "Ticks between rechecks of whether a villager can move.", ""],
      ru: ["Перепроверять каждые", "Через сколько тиков проверять снова, может ли житель двигаться.", ""],
      def: 100,
    },
    "entities.dab": {
      en: ["Far mobs think less", "A mob's AI runs less often the farther it is from players.", "Not vanilla: farms that rely on far mobs may slow down."],
      ru: ["Дальние мобы думают реже", "ИИ моба работает тем реже, чем дальше он от игроков.", "Не как в ванилле: фермы на дальних мобах могут замедлиться."],
      def: false,
    },
    "entities.dab_start_distance": {
      en: ["From distance", "Blocks from the player where mobs start thinking less.", ""],
      ru: ["С расстояния", "С какого расстояния от игрока мобы начинают думать реже.", ""],
    },
    "entities.dab_max_tick_freq": {
      en: ["At most every", "The most ticks between a far mob's thinking.", ""],
      ru: ["Не реже чем раз в", "Наибольший промежуток в тиках между раздумьями дальнего моба.", ""],
    },
    "entities.dab_activation_dist_mod": {
      en: ["Distance falloff", "How fast the interval grows with distance.", ""],
      ru: ["Рост с расстоянием", "Как быстро растёт промежуток с расстоянием.", ""],
    },
    "entities.max_collisions": {
      en: ["Mob pushing cap", "How many other mobs one mob pushes in a tick. 0: no cap, as vanilla.", "8 makes crowded pens cheap."],
      ru: ["Предел толкания мобов", "Сколько других мобов один моб толкает за тик. 0 — без предела, как в ванилле.", "8 делает тесные загоны дешёвыми."],
      def: 0,
    },
    "combat.legacy": {
      en: ["1.8 combat", "No attack cooldown or sweep, 1.8 weapon damage.", ""],
      ru: ["Бой как в 1.8", "Без перезарядки удара и размашистого удара, урон оружия как в 1.8.", ""],
      def: false,
    },
    "ai.provider": {
      en: ["Assistant", "Which API the assistant talks to. Off turns it off.", "The key is set below and kept in .horizon/ai-key, never in server.toml."],
      ru: ["Ассистент", "К какому API обращается ассистент. «Выключен» — ассистента нет.", "Ключ задаётся ниже и хранится в .horizon/ai-key, не в server.toml."],
      choices: {
        "": { en: "Off", ru: "Выключен" },
        anthropic: { en: "Claude API (Anthropic)", ru: "Claude API (Anthropic)" },
        openai: { en: "OpenAI-compatible", ru: "Совместимый с OpenAI" },
      },
      def: "",
    },
    "ai.model": {
      en: ["Model", "The provider's model name; empty: its default.", ""],
      ru: ["Модель", "Название модели у провайдера; пусто — модель по умолчанию.", ""],
      def: "",
    },
    "ai.url": {
      en: ["Base URL", "The API's base address, instead of the provider's own: a local Ollama, LM Studio, llama.cpp or another cloud.", "For example http://127.0.0.1:11434/v1 for Ollama. Empty: the provider's."],
      ru: ["Базовая ссылка", "Базовый адрес API вместо адреса провайдера: локальный Ollama, LM Studio, llama.cpp или другое облако.", "Например http://127.0.0.1:11434/v1 для Ollama. Пусто — адрес провайдера."],
      def: "",
    },
    "ai.max_steps": {
      en: ["Steps per request", "The most tool calls one request may make. 0: the default.", ""],
      ru: ["Шагов на запрос", "Сколько вызовов инструментов может сделать один запрос. 0 — по умолчанию.", ""],
      def: 0,
    },
    "ai.web": {
      en: ["Web access", "The assistant may read pages and download into downloads/.", ""],
      ru: ["Доступ в интернет", "Ассистент может читать страницы и скачивать в downloads/.", ""],
      def: false,
    },
    "ai.mods": {
      en: ["Mods may ask it", "Mods may ask the model a question (an NPC's words), no tools.", "An experiment."],
      ru: ["Моды могут спрашивать", "Моды могут задавать модели вопросы (реплики NPC), без инструментов.", "Эксперимент."],
      def: false,
    },
    "missing_mods.allow": {
      en: ["Open worlds with missing mods", "Open a world saved with mods that aren't loaded now instead of refusing it.", "Make a backup first."],
      ru: ["Открывать мир без модов", "Открывать мир, сохранённый с модами, которых сейчас нет, вместо отказа.", "Сначала сделайте резервную копию."],
    },
  },
};
