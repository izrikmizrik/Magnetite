//! The control API's actions on players and the world beyond vanilla's lists (docs/api/server.md):
//! heal, feed, kill, game mode, teleport, effects, temporary bans and mutes, time, weather and game
//! rules. Each runs console commands on the running game, as `admin`'s actions do, so it does what an
//! operator's command does. Every value that reaches a command is checked against a strict alphabet:
//! nothing in a body can add a word, a selector (`@a`) or a second command.

use crate::{admin, api::Shared, http::Response};
use serde_json::{Value, json};

/// An action and its console lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameAction {
    TempBan,
    Mute,
    Unmute,
    Heal,
    Feed,
    Kill,
    GameMode,
    Teleport,
    Effect,
    ClearEffects,
    Time,
    Weather,
    GameRule,
}

/// The longest reason taken (vanilla's chat line is 256).
const MAX_REASON: usize = 256;
/// The farthest a teleport may go from 0 (the world border's largest size, halved).
const MAX_COORDINATE: f64 = 30_000_000.0;

/// A player's name as vanilla allows one: letters, digits and `_`, 1 to 16. No selectors.
fn name(body: &Value, key: &str) -> Result<String, String> {
    let name = body[key].as_str().unwrap_or_default();
    if (1..=16).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        Ok(name.to_owned())
    } else {
        Err(format!(
            "the body needs \"{key}\": a player's name (1 to 16 letters, digits or _)"
        ))
    }
}

/// A resource location: `minecraft:speed`, or `speed` for the minecraft namespace.
fn resource(body: &Value, key: &str) -> Result<String, String> {
    let id = body[key].as_str().unwrap_or_default();
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let ok = |s: &str, extra: &[u8]| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'_' | b'-' | b'.')
                    || extra.contains(&b)
            })
    };
    if ok(namespace, b"") && ok(path, b"/") {
        Ok(format!("{namespace}:{path}"))
    } else {
        Err(format!(
            "the body needs \"{key}\": an id such as minecraft:speed"
        ))
    }
}

/// An optional one-line reason, with its leading space.
fn reason(body: &Value) -> Result<String, String> {
    match body["reason"].as_str().map(str::trim) {
        None | Some("") => Ok(String::new()),
        Some(r) if r.chars().count() <= MAX_REASON && !r.chars().any(char::is_control) => {
            Ok(format!(" {r}"))
        }
        Some(_) => Err(format!(
            "\"reason\" is one line of at most {MAX_REASON} characters"
        )),
    }
}

/// A duration as Horizon's tempban and mute take it: a whole number and s, m, h, d or w.
fn duration(body: &Value, required: bool) -> Result<Option<String>, String> {
    let Some(text) = body["duration"].as_str() else {
        return if required {
            Err("the body needs \"duration\": such as 30m, 12h or 7d".into())
        } else {
            Ok(None)
        };
    };
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    if (1..=9).contains(&number.len())
        && number.bytes().all(|b| b.is_ascii_digit())
        && matches!(unit, "s" | "m" | "h" | "d" | "w")
    {
        Ok(Some(text.to_owned()))
    } else {
        Err("\"duration\" is a whole number and s, m, h, d or w: 30m, 12h, 7d".into())
    }
}

fn whole(body: &Value, key: &str, range: std::ops::RangeInclusive<i64>) -> Result<i64, String> {
    body[key]
        .as_i64()
        .filter(|v| range.contains(v))
        .ok_or_else(|| {
            format!(
                "\"{key}\" is a whole number from {} to {}",
                range.start(),
                range.end()
            )
        })
}

fn coordinate(body: &Value, key: &str, limit: f64) -> Result<f64, String> {
    body[key]
        .as_f64()
        .filter(|v| v.is_finite() && v.abs() <= limit)
        .ok_or_else(|| format!("the body needs \"{key}\": a number within ±{limit}"))
}

/// A word from a fixed list.
fn one_of<'a>(body: &Value, key: &str, words: &[&'a str]) -> Result<&'a str, String> {
    let given = body[key].as_str().unwrap_or_default();
    words
        .iter()
        .find(|w| **w == given)
        .copied()
        .ok_or_else(|| format!("\"{key}\" is one of: {}", words.join(", ")))
}

impl GameAction {
    /// The console lines for a request body, or what is wrong with it.
    pub fn lines(self, body: &Value) -> Result<Vec<String>, String> {
        let player = || name(body, "name");
        Ok(match self {
            Self::TempBan => vec![format!(
                "tempban {} {}{}",
                player()?,
                duration(body, true)?.unwrap_or_default(),
                reason(body)?
            )],
            Self::Mute => {
                let duration = duration(body, false)?.map(|d| format!(" {d}"));
                vec![format!(
                    "mute {}{}{}",
                    player()?,
                    duration.unwrap_or_default(),
                    reason(body)?
                )]
            }
            Self::Unmute => vec![format!("unmute {}", player()?)],
            // Instant health heals 4 << amplifier: 4096 at 10, more than any maximum health.
            Self::Heal => vec![
                format!(
                    "effect give {} minecraft:instant_health 1 10 true",
                    player()?
                ),
                format!("extinguish {}", player()?),
            ],
            // Saturation adds amplifier + 1 food and twice that saturation: 20 fills both.
            Self::Feed => vec![format!(
                "effect give {} minecraft:saturation 1 19 true",
                player()?
            )],
            Self::Kill => vec![format!("kill {}", player()?)],
            Self::GameMode => vec![format!(
                "gamemode {} {}",
                one_of(
                    body,
                    "mode",
                    &["survival", "creative", "adventure", "spectator"]
                )?,
                player()?
            )],
            Self::Teleport => {
                let who = player()?;
                if body.get("to").is_some() {
                    vec![format!("tp {who} {}", name(body, "to")?)]
                } else {
                    let (x, y, z) = (
                        coordinate(body, "x", MAX_COORDINATE)?,
                        coordinate(body, "y", 20_000_000.0)?,
                        coordinate(body, "z", MAX_COORDINATE)?,
                    );
                    let tp = format!("tp {who} {x} {y} {z}");
                    if body.get("dimension").is_some() {
                        vec![format!(
                            "execute in {} run {tp}",
                            resource(body, "dimension")?
                        )]
                    } else {
                        vec![tp]
                    }
                }
            }
            Self::Effect => {
                let seconds = if body["seconds"].as_str() == Some("infinite") {
                    "infinite".to_owned()
                } else {
                    whole(body, "seconds", 1..=1_000_000)?.to_string()
                };
                let amplifier = match body.get("amplifier") {
                    None => 0,
                    Some(_) => whole(body, "amplifier", 0..=255)?,
                };
                vec![format!(
                    "effect give {} {} {seconds} {amplifier} {}",
                    player()?,
                    resource(body, "effect")?,
                    body["hide_particles"].as_bool().unwrap_or(false)
                )]
            }
            Self::ClearEffects => match body.get("effect") {
                None | Some(Value::Null) => vec![format!("effect clear {}", player()?)],
                Some(_) => vec![format!(
                    "effect clear {} {}",
                    player()?,
                    resource(body, "effect")?
                )],
            },
            Self::Time => match &body["value"] {
                Value::Number(_) => {
                    vec![format!(
                        "time set {}",
                        whole(body, "value", 0..=i64::from(i32::MAX))?
                    )]
                }
                _ => vec![format!(
                    "time set {}",
                    one_of(body, "value", &["day", "noon", "night", "midnight"])?
                )],
            },
            Self::Weather => {
                let kind = one_of(body, "kind", &["clear", "rain", "thunder"])?;
                match body.get("seconds") {
                    None => vec![format!("weather {kind}")],
                    Some(_) => vec![format!(
                        "weather {kind} {}s",
                        whole(body, "seconds", 1..=1_000_000)?
                    )],
                }
            }
            Self::GameRule => {
                let rule = body["rule"].as_str().unwrap_or_default();
                if !(1..=64).contains(&rule.len())
                    || !rule
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.'))
                {
                    return Err("the body needs \"rule\": a game rule's name".into());
                }
                let value = match &body["value"] {
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) if n.is_i64() => n.to_string(),
                    _ => return Err("\"value\" is true, false or a whole number".into()),
                };
                vec![format!("gamerule {rule} {value}")]
            }
        })
    }
}

/// `POST /api/v1/players/<action>` and `/api/v1/world/<action>`: the console's lines, in order.
pub fn act(shared: &Shared, action: GameAction, body: &[u8]) -> Response {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let lines = match action.lines(&body) {
        Ok(lines) => lines,
        Err(e) => return Response::error(400, &e),
    };
    let mut game = match admin::running(shared) {
        Ok(game) => game,
        Err(response) => return response,
    };
    let mut output = Vec::new();
    for line in &lines {
        match game.ask(&format!("console {line}")) {
            Ok(reply) => {
                output.extend(reply["output"].as_array().into_iter().flatten().cloned());
            }
            Err(e) => return Response::error(409, &format!("the game didn't answer: {e}")),
        }
        crate::supervisor::note(shared, "INFO", &format!("Control API: {line}"));
    }
    Response::json(200, &json!({ "output": output }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(action: GameAction, body: Value) -> Result<Vec<String>, String> {
        action.lines(&body)
    }

    #[test]
    fn actions_become_console_lines() {
        assert_eq!(
            lines(GameAction::Heal, json!({"name": "Kim_0"})).unwrap(),
            [
                "effect give Kim_0 minecraft:instant_health 1 10 true",
                "extinguish Kim_0"
            ]
        );
        assert_eq!(
            lines(
                GameAction::TempBan,
                json!({"name": "Lou", "duration": "12h", "reason": " griefing "})
            )
            .unwrap(),
            ["tempban Lou 12h griefing"]
        );
        assert_eq!(
            lines(GameAction::Mute, json!({"name": "Lou"})).unwrap(),
            ["mute Lou"]
        );
        assert_eq!(
            lines(
                GameAction::Teleport,
                json!({"name": "Lou", "x": 1.5, "y": 64, "z": -3, "dimension": "the_nether"})
            )
            .unwrap(),
            ["execute in minecraft:the_nether run tp Lou 1.5 64 -3"]
        );
        assert_eq!(
            lines(GameAction::Teleport, json!({"name": "Lou", "to": "Kim"})).unwrap(),
            ["tp Lou Kim"]
        );
        assert_eq!(
            lines(
                GameAction::Effect,
                json!({"name": "Lou", "effect": "speed", "seconds": 30, "amplifier": 1})
            )
            .unwrap(),
            ["effect give Lou minecraft:speed 30 1 false"]
        );
        assert_eq!(
            lines(GameAction::Time, json!({"value": 6000})).unwrap(),
            ["time set 6000"]
        );
        assert_eq!(
            lines(GameAction::Weather, json!({"kind": "rain", "seconds": 60})).unwrap(),
            ["weather rain 60s"]
        );
        assert_eq!(
            lines(
                GameAction::GameRule,
                json!({"rule": "keep_inventory", "value": true})
            )
            .unwrap(),
            ["gamerule keep_inventory true"]
        );
    }

    #[test]
    fn nothing_in_a_body_reaches_past_its_word() {
        for body in [
            json!({"name": "@a"}),
            json!({"name": "Lou Kim"}),
            json!({"name": "Lou\nstop"}),
            json!({"name": ""}),
            json!({"name": "seventeen_letters"}),
        ] {
            assert!(lines(GameAction::Kill, body.clone()).is_err(), "{body}");
        }
        assert!(lines(GameAction::Teleport, json!({"name": "Lou", "to": "@r"})).is_err());
        assert!(
            lines(
                GameAction::Effect,
                json!({"name": "Lou", "effect": "speed 1 255", "seconds": 1})
            )
            .is_err()
        );
        assert!(
            lines(
                GameAction::Effect,
                json!({"name": "Lou", "effect": "speed", "seconds": 1, "amplifier": 256})
            )
            .is_err()
        );
        assert!(
            lines(
                GameAction::TempBan,
                json!({"name": "Lou", "duration": "1y"})
            )
            .is_err()
        );
        assert!(lines(GameAction::TempBan, json!({"name": "Lou"})).is_err());
        assert!(lines(GameAction::GameMode, json!({"name": "Lou", "mode": "god"})).is_err());
        assert!(lines(GameAction::GameRule, json!({"rule": "a b", "value": 1})).is_err());
        assert!(
            lines(
                GameAction::GameRule,
                json!({"rule": "keep_inventory", "value": "true; stop"})
            )
            .is_err()
        );
        assert!(
            lines(
                GameAction::Teleport,
                json!({"name": "Lou", "x": 1e9, "y": 0, "z": 0})
            )
            .is_err()
        );
        assert!(lines(GameAction::Mute, json!({"name": "Lou", "reason": "a\nb"})).is_err());
    }
}
