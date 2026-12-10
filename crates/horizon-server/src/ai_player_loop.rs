//! The AI player's loop (`[ai_player]`): while the game runs, its body is in the game (`ai-join`, the game's
//! `GuestKind::Ai`), and `[ai]`'s model takes a turn when something happens (a chat line, a player joining or
//! leaving, a death) or after a quiet while, never more than `turns_per_minute`. A turn is the news since the
//! last and what it sees (`ai-status`), then the model's tool calls (`ai_player::action`), done in order.
//! Its uuid, name and skin are kept in `.horizon/ai-player.json`: the same player after a restart, with its
//! inventory (the game saves its file as a player's), and its last name and skin.
//!
//! The loop runs outside the game's ticks: a slow model never slows the server. What has to be quick (fighting
//! back) is the reflexes' job, which the game runs every tick (next).

use crate::{ai, ai_knowledge, ai_player, ai_skin, api::Shared, engine};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(1);
/// The turns of history the model is sent again: enough to follow a conversation.
const KEEP_MESSAGES: usize = 24;

/// What `.horizon/ai-player.json` keeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub uuid: u128,
    pub name: String,
    /// The skin request it last took (`ai_skin::source`'s input), and its signed properties.
    pub skin: Value,
    pub properties: Vec<Value>,
}

/// The configured skin as a request: `"steve:slim"`, `"mojang:Name"`, `"ely:Name"`; empty is a default one.
pub fn configured_skin(text: &str) -> Value {
    let text = text.trim();
    match text.split_once(':') {
        Some(("mojang", name)) => json!({ "mojang": name }),
        Some(("ely", name)) => json!({ "ely": name }),
        Some((person, "slim")) => json!({ "default": person, "slim": true }),
        _ if text.is_empty() => json!({ "default": "steve" }),
        _ => json!({ "default": text }),
    }
}

/// The identity kept, or a new one: a uuid that shows the configured default skin (or Steve's under a
/// player's skin), from a seed of the clock.
pub fn identity(dir: &Path, name: &str, skin: &str) -> Result<Identity, String> {
    let path = dir.join(".horizon/ai-player.json");
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
        && let Some(uuid) = v["uuid"]
            .as_str()
            .and_then(|u| u128::from_str_radix(u, 16).ok())
    {
        return Ok(Identity {
            uuid,
            name: v["name"].as_str().unwrap_or(name).to_owned(),
            skin: v["skin"].clone(),
            properties: v["properties"].as_array().cloned().unwrap_or_default(),
        });
    }
    let skin = configured_skin(skin);
    let source = ai_skin::source(&skin)?;
    let (person, slim) = match &source {
        ai_skin::Source::Default { person, slim } => (person.as_str(), *slim),
        _ => ("steve", false),
    };
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let uuid = ai_skin::uuid_for(person, slim, seed).ok_or("no such default skin")?;
    let properties = ai_skin::fetch(&source)?;
    let identity = Identity {
        uuid,
        name: name.to_owned(),
        skin,
        properties,
    };
    save(dir, &identity);
    Ok(identity)
}

fn save(dir: &Path, identity: &Identity) {
    let v = json!({
        "uuid": format!("{:032x}", identity.uuid),
        "name": identity.name,
        "skin": identity.skin,
        "properties": identity.properties,
    });
    let _ = std::fs::create_dir_all(dir.join(".horizon"));
    let _ = std::fs::write(dir.join(".horizon/ai-player.json"), v.to_string());
}

/// The game's events since the last turn as the model reads them (`ai_player::news`), less its own.
pub fn events_for_turn(events: &[Value], own_name: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e["player"].as_str() != Some(own_name))
        .filter_map(|e| {
            let kind = e["type"].as_str()?;
            let player = e["player"].as_str().unwrap_or("?");
            match kind {
                "chat" => Some(json!({ "kind": "chat", "player": player, "text": e["message"] })),
                "join" | "leave" | "death" | "advancement" => Some(json!({
                    "kind": kind,
                    "text": e.get("message").and_then(Value::as_str).map_or_else(|| player.to_owned(), |m| format!("{player}: {m}")),
                })),
                _ => None,
            }
        })
        .collect()
}

/// The tools in the shape `ai::Model::body_for` takes.
fn tool_list() -> Vec<Value> {
    ai_player::tools()
        .into_iter()
        .map(|t| json!({ "name": t["name"], "description": t["description"], "input_schema": t["inputSchema"] }))
        .collect()
}

/// Starts the loop when `[ai_player] enabled`.
pub fn start(shared: Arc<Shared>) {
    let Ok(config) = horizon_server_launch::config::Config::load(&shared.dir) else {
        return;
    };
    let settings = config.ai_player;
    if !settings.enabled {
        return;
    }
    let _ = thread::Builder::new()
        .name("ai-player".into())
        .spawn(move || run(&shared, settings));
}

fn note(shared: &Shared, text: &str) {
    crate::supervisor::note(shared, "INFO", &format!("AI player: {text}"));
}

fn run(shared: &Arc<Shared>, settings: horizon_server_launch::config::AiPlayer) {
    let model = match ai::model(&shared.dir) {
        Ok(m) => m,
        Err(e) => return note(shared, &format!("off: {e}")),
    };
    let name = if settings.name.is_empty() {
        "Claude".to_owned()
    } else {
        settings.name.clone()
    };
    if !ai_player::valid_name(&name) {
        return note(shared, &format!("off: {name:?} isn't a player name"));
    }
    let mut me = match identity(&shared.dir, &name, &settings.skin) {
        Ok(me) => me,
        Err(e) => return note(shared, &format!("off: {e}")),
    };
    let idle = Duration::from_secs(u64::from(if settings.idle_seconds == 0 {
        60
    } else {
        settings.idle_seconds
    }));
    let per_minute = if settings.turns_per_minute == 0 {
        6
    } else {
        settings.turns_per_minute as usize
    };
    let mut joined_pid = None;
    let mut since = shared.events.lock().unwrap().after(u64::MAX, &|_| false).0;
    let mut waiting: Vec<Value> = Vec::new();
    let mut last_turn = Instant::now();
    let mut turns: Vec<Instant> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    loop {
        thread::sleep(POLL);
        let (pid, running) = {
            let state = shared.state.lock().unwrap();
            (state.engine_pid, state.phase == crate::api::Phase::Running)
        };
        let (Some(pid), true) = (pid, running) else {
            joined_pid = None;
            continue;
        };
        let Ok(mut game) = engine::Control::connect(&shared.dir) else {
            continue;
        };
        if joined_pid != Some(pid) {
            match game.ask(&ai_skin::join_request(me.uuid, &me.name, &me.properties)) {
                Ok(reply) if reply["ok"] == true => {
                    joined_pid = Some(pid);
                    note(shared, &format!("{} joined", me.name));
                }
                Ok(reply) => {
                    note(shared, &format!("couldn't join: {}", reply["error"]));
                    thread::sleep(Duration::from_secs(30));
                    continue;
                }
                Err(_) => continue,
            }
        }
        let (last, events) = shared.events.lock().unwrap().after(since, &|_| true);
        since = last;
        waiting.extend(events_for_turn(&events, &me.name));
        let now = Instant::now();
        turns.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if !ai_player::turn_due(
            waiting.len(),
            now.duration_since(last_turn),
            idle,
            &turns,
            per_minute,
            now,
        ) {
            continue;
        }
        last_turn = now;
        turns.push(now);
        let sees = game
            .ask(&format!(
                "ai-status {}",
                json!({ "uuid": format!("{:032x}", me.uuid) })
            ))
            .unwrap_or_else(|e| json!({ "error": e.to_string() }));
        messages.push(json!({ "role": "user", "content": ai_player::news(&std::mem::take(&mut waiting), &sees) }));
        if let Err(e) = take_turn(shared, &model, &mut game, &mut me, &mut messages) {
            note(shared, &format!("a turn failed: {e}"));
        }
        // The history the model is sent again: the last messages, from a user message on.
        if messages.len() > KEEP_MESSAGES {
            let mut cut = messages.len() - KEEP_MESSAGES;
            while cut < messages.len() && !is_plain_user(&messages[cut]) {
                cut += 1;
            }
            messages.drain(..cut);
        }
    }
}

/// A user message of news, not of tool results: where a kept history may start.
fn is_plain_user(message: &Value) -> bool {
    message["role"] == "user" && message["content"].is_string()
}

thread_local! {
    /// The knowledge base, on the loop's thread, read again when its files change.
    static KNOWLEDGE: std::cell::RefCell<ai_knowledge::Knowledge> = std::cell::RefCell::default();
}

/// One turn: the model's calls, done, until it ends the turn or its steps run out.
fn take_turn(
    shared: &Arc<Shared>,
    model: &ai::Model,
    game: &mut engine::Control,
    me: &mut Identity,
    messages: &mut Vec<Value>,
) -> Result<(), String> {
    let system = ai_knowledge::system_with(
        ai_player::SYSTEM,
        ai_knowledge::role(&shared.dir).as_deref(),
    );
    KNOWLEDGE.with_borrow_mut(|k| k.refresh(&shared.dir.join(".horizon").join("ai-knowledge")));
    for _ in 0..model.steps.max(1) {
        let reply = model.send_body(&model.body_for(&system, &tool_list(), messages))?;
        let turn = model.turn(&reply)?;
        messages.push(turn.message.clone());
        if turn.calls.is_empty() {
            return Ok(());
        }
        let mut results = Vec::new();
        let mut pictures = Vec::new();
        for call in &turn.calls {
            let (text, failed) = match ai_player::action(&call.name, &call.input) {
                Ok(None) => ("ok".to_owned(), false),
                Ok(Some(action)) if action["do"] == "look" => match look(shared, game, me) {
                    Ok(png) if model.provider == "anthropic" => {
                        pictures.push((call.id.clone(), png));
                        continue;
                    }
                    Ok(_) => (
                        "your model can't take pictures: ask what is near in words".to_owned(),
                        true,
                    ),
                    Err(e) => (e, true),
                },
                Ok(Some(action)) => match act(shared, game, me, &action) {
                    Ok(text) => (text, false),
                    Err(e) => (e, true),
                },
                Err(e) => (e, true),
            };
            results.push((call.id.clone(), text, failed));
        }
        let mut answer = model.results(&results);
        // A picture goes back as an image in its tool result (the Claude API's).
        if !pictures.is_empty() {
            use base64::Engine;
            let blocks = pictures.into_iter().map(|(id, png)| {
                json!({
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": [{ "type": "image", "source": {
                        "type": "base64",
                        "media_type": "image/png",
                        "data": base64::engine::general_purpose::STANDARD.encode(png),
                    } }],
                })
            });
            match answer.first_mut().and_then(|m| m["content"].as_array_mut()) {
                Some(content) => content.extend(blocks),
                None => {
                    answer = vec![json!({ "role": "user", "content": blocks.collect::<Vec<_>>() })]
                }
            }
        }
        messages.extend(answer);
    }
    Ok(())
}

/// A picture from the AI player's eyes, looking where it looks (the photo camera's): its PNG.
fn look(
    shared: &Arc<Shared>,
    game: &mut engine::Control,
    me: &Identity,
) -> Result<Vec<u8>, String> {
    let status = game
        .ask(&format!(
            "ai-status {}",
            json!({ "uuid": format!("{:032x}", me.uuid) })
        ))
        .map_err(|e| format!("the game didn't answer: {e}"))?;
    let p = status["position"]
        .as_array()
        .ok_or("you aren't in the world")?;
    let at: Vec<f64> = p.iter().filter_map(Value::as_f64).collect();
    let [x, y, z] = <[f64; 3]>::try_from(at).map_err(|_| "you aren't in the world")?;
    let (yaw, pitch) = (
        status["yaw"].as_f64().unwrap_or(0.0),
        status["pitch"].as_f64().unwrap_or(0.0),
    );
    let (yr, pr) = (yaw.to_radians(), pitch.to_radians());
    let dir = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
    let eye = [x, y + 1.62, z];
    let target = [0, 1, 2].map(|k| (eye[k] + dir[k] * 32.0).round() as i64);
    let from = eye.map(|v| v.round() as i64);
    let shot = json!({ "from": from, "target": target, "width": 768, "height": 432, "render_distance": 8 });
    let taken = crate::photo::take(shared, &shot).map_err(|(_, e)| e)?;
    let path = shared.dir.join(taken["path"].as_str().ok_or("no picture")?);
    std::fs::read(&path).map_err(|e| e.to_string())
}

/// Does one checked action (`ai_player::action`'s) through the game.
fn act(
    shared: &Arc<Shared>,
    game: &mut engine::Control,
    me: &mut Identity,
    action: &Value,
) -> Result<String, String> {
    let ask = |game: &mut engine::Control, line: String| -> Result<Value, String> {
        let reply = game
            .ask(&line)
            .map_err(|e| format!("the game didn't answer: {e}"))?;
        match reply.get("error") {
            Some(e) => Err(e.as_str().unwrap_or("refused").to_owned()),
            None => Ok(reply),
        }
    };
    match action["do"].as_str().unwrap_or_default() {
        "search_knowledge" => {
            let query = action["query"].as_str().unwrap_or_default();
            Ok(KNOWLEDGE.with_borrow(|k| {
                if k.is_empty() {
                    return "nothing is written down for you on this server".to_owned();
                }
                let found = k.search(query, 4);
                if found.is_empty() {
                    return format!("nothing written matches {query:?}");
                }
                found
                    .iter()
                    .map(|c| {
                        format!(
                            "[{}]
{}",
                            c.file, c.text
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(
                        "

---

",
                    )
            }))
        }
        "say" => {
            // Chat in its name (a line as a player's, unsigned: the server's own player has no chat key).
            let line = json!({ "text": format!("<{}> {}", me.name, action["text"].as_str().unwrap_or_default()) });
            ask(game, format!("console tellraw @a {line}"))?;
            Ok("said".into())
        }
        "rename" => {
            let new = action["name"].as_str().unwrap_or_default().to_owned();
            ask(game, ai_skin::profile_request(me.uuid, Some(&new), None))?;
            note(shared, &format!("{} is now {new}", me.name));
            me.name = new;
            save(&shared.dir, me);
            Ok("renamed".into())
        }
        "set_skin" => {
            let source = ai_skin::source(&action["skin"])?;
            let properties = ai_skin::fetch(&source)?;
            ask(
                game,
                ai_skin::profile_request(me.uuid, None, Some(&properties)),
            )?;
            me.skin = action["skin"].clone();
            me.properties = properties;
            save(&shared.dir, me);
            Ok("your skin changed".into())
        }
        "go_to" | "look_at" | "break_block" | "place_block" | "attack" | "use_item"
        | "plan_build" | "build" | "stop" | "set_reflexes" | "use_reflex" | "craft" | "mine" => {
            let mut request = action.clone();
            request["uuid"] = json!(format!("{:032x}", me.uuid));
            let reply = ask(game, format!("ai-act {request}"))?;
            Ok(reply.to_string())
        }
        other => Err(format!("your body can't {other} yet")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configured_skin_is_read() {
        assert_eq!(configured_skin(""), json!({ "default": "steve" }));
        assert_eq!(
            configured_skin("alex:slim"),
            json!({ "default": "alex", "slim": true })
        );
        assert_eq!(
            configured_skin("mojang:Notch"),
            json!({ "mojang": "Notch" })
        );
        assert_eq!(configured_skin("ely:someone"), json!({ "ely": "someone" }));
        assert_eq!(configured_skin("kai"), json!({ "default": "kai" }));
    }

    #[test]
    fn its_own_lines_arent_news() {
        let events = [
            json!({ "type": "chat", "player": "Kim", "message": "hi Claude" }),
            json!({ "type": "chat", "player": "Claude", "message": "hello" }),
            json!({ "type": "saving" }),
            json!({ "type": "join", "player": "Bob" }),
        ];
        let news = events_for_turn(&events, "Claude");
        assert_eq!(news.len(), 2);
        assert_eq!(
            news[0],
            json!({ "kind": "chat", "player": "Kim", "text": "hi Claude" })
        );
        assert_eq!(news[1]["kind"], "join");
    }

    #[test]
    fn the_identity_is_kept_across_restarts() {
        let dir = std::env::temp_dir().join(format!("horizon-ai-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = identity(&dir, "Claude", "zuri:slim").unwrap();
        assert_eq!(ai_skin::default_skin(first.uuid), ("zuri", true));
        assert!(first.properties.is_empty());
        let again = identity(&dir, "Other", "steve").unwrap();
        assert_eq!(again, first, "the file wins over the settings");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_history_starts_at_news() {
        assert!(is_plain_user(&json!({ "role": "user", "content": "news" })));
        assert!(!is_plain_user(
            &json!({ "role": "user", "content": [{ "type": "tool_result" }] })
        ));
        assert!(!is_plain_user(
            &json!({ "role": "assistant", "content": "x" })
        ));
    }
}
