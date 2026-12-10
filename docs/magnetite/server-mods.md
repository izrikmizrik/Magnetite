# Серверные моды: гайд

Серверный мод работает только на сервере. Игрокам его ставить не нужно: зайти можно с чистым
Magnetite, Horizon и (если у сервера нет модов для обеих сторон) с ванильным клиентом. Это аналог
плагинов Paper: команды, события, планировщик, права, свои настройки, чат-боты, мини-игры,
защита территорий, NPC с ИИ.

Общий гайд по модам — [modding.md](modding.md), все хуки и методы — [справочник](modding-reference.md).
Здесь только то, что касается сервера.

## 1. Серверный, клиентский или общий

Сторону мода задаёт строка `side` в `horizon-mod.toml`:

| `side` | Где ставится | Нужен ли игрокам |
| --- | --- | --- |
| `"server"` | только на сервере (и в одиночной игре, где сервер встроен) | нет, при входе не сверяется |
| `"both"` | на сервере и у каждого игрока | да: без него (или с другой версией) вход отклоняется с перечнем модов |
| `"client"` (по умолчанию, если строки нет) | только у игрока | нет |

Мод с `side = "server"` сервер **отклонит при загрузке**, назвав причину, если в нём есть то, что обязан
знать каждый клиент:

- новые блоки, предметы, сущности блоков, жидкости (`data/<id>/horizon/` или объявленные кодом);
- слушатель клиентского хука или часть (part), которая его слушает;
- обязательный payload, который сервер шлёт клиентам.

Можно: ассеты, переводы и данные, которые ваниль синхронизирует сама (рецепты, лут, теги,
функции, достижения). Новые блоки и предметы требуют `side = "both"`. Тогда сервер может сам
прислать мод игрокам Magnetite: [Моды от сервера](modding.md#моды-от-сервера).

## 2. Какой вид мода выбрать

| Вид | Для сервера | Заметки |
| --- | --- | --- |
| **WebAssembly** (`mod.wasm` из Rust) | основной путь | песочница, лимиты времени и памяти, один файл на все ОС; падение мода не роняет сервер |
| **Lua** | быстрые скрипты, без сборки | LuaJIT; полное доверие, ставьте только то, что прочитали |
| **Нативный** (Rust) | тяжёлые моды, где важна каждая миллисекунда | собирается вместе с движком в отдельную сборку сервера (раздел 6); без песочницы |
| **Контентный** | датапаки: рецепты, лут, функции | без кода |

## 3. Первый серверный мод (WebAssembly)

```sh
cargo horizon-mod new welcome --template wasm
cd welcome
```

В `horizon-mod.toml` поставьте сторону:

```toml
id = "welcome"
name = "Welcome"
version = "1.0.0"
api = "0.2"
side = "server"
```

`src/lib.rs`: приветствие при входе, команда `/welcome reload` для операторов и напоминание через
минуту после входа.

```rust
use mod_api::prelude::*;

const REMINDER: u64 = 1;

#[derive(Default)]
pub struct Welcome;

#[mod_api::horizon_mod]
impl Hooks for Welcome {
    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        // `welcome` для всех, `welcome reload` только с уровнем прав 4 (оператор).
        event.commands.extend([
            Command::new("welcome"),
            Command::op("welcome reload", 4),
        ]);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        let path: Vec<&str> = event.command.literals.iter().map(String::as_str).collect();
        match path.as_slice() {
            ["welcome"] => {
                let _ = host.commands().feedback(Text::literal("Добро пожаловать!"));
            }
            ["welcome", "reload"] => {
                let _ = host.commands().feedback(Text::literal("Настройки перечитаны."));
            }
            _ => return Flow::Continue, // не наша команда
        }
        Flow::Cancel // команда обработана
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, _: &mut PlayerLoggedInEvent<'_>) {
        let _ = host.messages().broadcast(Text::literal("На сервер зашёл новый игрок!"));
        // 1200 тиков = минута при 20 TPS.
        let _ = host.schedule_task(1200, REMINDER);
    }

    fn scheduled_task(&self, host: &mut dyn ServerHost, event: &mut ScheduledTaskEvent<'_>) {
        // Каждого мода спрашивают о каждой задаче: отбираем свои.
        if event.owner != "welcome" || event.token != REMINDER {
            return;
        }
        let _ = host.messages().broadcast(Text::literal("Не забудьте /welcome"));
    }
}
```

Собрать:

```sh
cargo horizon-mod build --wasm      # target/welcome.hmod
```

Точные поля событий — в [справочнике](modding-reference.md) и в книге (`docs/modding/src`):
[команды](../modding/src/how-to/entities/server-commands.md),
[отложенные задачи](../modding/src/how-to/world/delayed-tasks.md),
[настройки мода](../modding/src/how-to/mod-settings.md).

## 4. Установка на сервер

Папка сервера — та, где лежит `server.toml` (в лаунчере: «Серверы» → сервер → «Открыть папку сервера»).

1. Положите `.hmod` в `horizon-mods/` в папке сервера (папку создайте, если её нет).
2. Включите мод строкой в `horizon-mods.txt` в той же папке сервера:

   ```text
   mod.welcome:true
   ```

3. Перезапустите сервер (кнопкой в панели, в лаунчере или `horizon-server restart`).
4. Проверьте, что мод загружен: `GET /api/v1/mods` (список загруженных модов). Мод, который не
   загрузился, пишет причину в лог сервера: панель → «Консоль».

`horizon-mods.txt` можно создать и править прямо в веб-панели: «Файлы». Сам `.hmod` пока кладётся
в папку руками.

Lua-мод ставится так же (`.hmod` со скриптами в `data/<id>/scripts/`). Нативный мод в
`horizon-mods/` не грузится: см. раздел 6.

## 5. Что умеет серверный мод

Основное (полный список — [справочник](modding-reference.md)):

| Задача | Хуки и методы |
| --- | --- |
| Команды | `register_commands`, `run_mod_command`, `tab_complete`; `Command::op(..., уровень)` для прав; `host.commands().feedback(...)` — ответ отправителю |
| Чат | `broadcast_message`, `host.messages().broadcast(...)`, `host.messages().text_allowed(...)` (чат-фильтр сервера) |
| Игроки | `player_logged_in`, `player_command` (любая команда игрока, можно отменить), `permissions_changed`, `host.players().server_players()` |
| Планировщик | `host.schedule_task(тики, токен)`, `host.cancel_task(id)`, хук `scheduled_task` |
| Консоль | `host.run_command("...")`, `run_command_with_output` — как из консоли сервера, уровень прав 4 |
| Настройки мода | `register_configs`, `config_loading`, `config_reloading`: файл в `config/` папки сервера |
| Мир | события блоков и сущностей, свои измерения ([runtime levels](../modding/src/how-to/world/runtime-levels.md)), области чанков для игрока (`max_viewed_*` в `server.toml`) |
| 3D-модели на сущностях | `show_entity_model` с `.glb` из `horizon-content/` (видят клиенты Magnetite) |
| ИИ для NPC | `ask_ai` и хук `ai_answer`, если в `server.toml` `[ai] mods = true` |

Хуки помечены стороной: в серверном моде работают хуки со стороной «сервер» и «обе».

## 6. Нативные серверные моды

Нативный мод компилируется вместе с движком. Для выделенного сервера лаунчер собирает отдельную
программу сервера:

```sh
horizon-launcher native-build ПАПКА_С_МОДАМИ --server-output ВЫХОД --version ТЕГ --trust-native-code
```

Затем укажите её серверу (в панели: «Настройки» → «Программа игры», или командой):

```sh
horizon-server --dir СЕРВЕР config set engine.path=/абсолютный/путь/horizon-engine
horizon-server --dir СЕРВЕР restart
```

Собирайте на той же ОС и архитектуре, что и сервер. Обновления сервера такую программу не
пересобирают: для новой версии соберите новую папку и смените `engine.path`. Подробно:
[hosting.md](../hosting.md#native-server-export).

## 7. Производительность и надёжность

- Хуки идут на потоке сервера: долгий хук — это лаг всего сервера. Тяжёлую работу делите на части
  через `schedule_task`.
- Wasm-мод, превысивший время хука или память, останавливается, сервер продолжает работать
  ([wasm-group-faults](../design/wasm-group-faults.md)).
- Мир бит в бит совпадает с ванилью, пока моды его не меняют. Мод не должен зависеть от
  случайностей вне API (времени системы, порядка в `HashMap`), иначе мир перестанет совпадать
  между запусками.
- Мир, созданный с модом биомов, без этого мода не откроется: см. `[missing_mods]` в
  [hosting.md](../hosting.md).

## 8. Частые вопросы

**Игроку пишут «не хватает мода».** У мода `side = "both"` (или нет строки `side`, тогда он
клиентский и на сервере не нужен). Серверному моду нужна строка `side = "server"`.

**Сервер пишет, что мод отклонён.** В серверном моде есть блоки, предметы или клиентские хуки:
уберите их или сделайте мод `side = "both"`.

**Команда не появилась.** Мод не включён в `horizon-mods.txt`, или `run_mod_command` возвращает
`Flow::Continue` для своей команды. Список команд перестраивается при `/reload` и при старте мира.

**Как перечитать настройки без перезапуска.** `/reload` вызывает `config_reloading` и заново
опрашивает `register_commands`.
