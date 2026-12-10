//! The AI player's mining in its body (`ai-act` `mine`): a staircase down to a level or a branch mine at
//! one (`horizon_client::ai_mining`), dug a block at a time as a player digs it: its best pickaxe in hand,
//! the block's time to break (vanilla's hardness, tool and harvest rule, without enchantments or effects),
//! then broken. It knows only what it exposes (`Known`, no x-ray); an ore it uncovers within reach it digs
//! out, its vein after it; a block with lava, water or sand and gravel above it stops the mine, as the
//! model is told, rather than flooding or burying it.

use super::ai_body::{FALL, WALKS};
use crate::game::Game;
use horizon_client::ai_mining::{
    Cell, Danger, Dig, Heading, Known, branch_mine, danger, staircase,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

/// A mine in progress.
pub(super) struct Mine {
    steps: VecDeque<Dig>,
    known: Known,
    /// Ticks left on the block it digs, and which.
    digging: Option<([i32; 3], u32)>,
    /// Ticks it has walked toward the step due, to give up when stuck.
    walking: u32,
    /// Ores it dug out, by kind.
    dug: HashMap<String, u32>,
    /// Ores queued already, so a vein is dug once.
    queued: HashSet<[i32; 3]>,
    /// Why it stopped, once it did.
    pub(super) stopped: Option<String>,
}

thread_local! {
    pub(super) static MINES: RefCell<HashMap<u128, Mine>> = RefCell::new(HashMap::new());
}

/// How far its hands reach a block it digs (a player's block reach, from the eye).
const REACH: f64 = 4.5;
/// Ticks walking to the next step of a mine before it counts as stuck.
const STUCK: u32 = 100;

/// Ticks to break a block of `hardness` with a tool of `speed` (1: a hand), as vanilla's progress adds up:
/// `speed / hardness / (30 when it may harvest the block, else 100)` a tick, done at 1. Instant at 0.
pub(super) fn dig_ticks(hardness: f32, speed: f32, harvest: bool) -> u32 {
    if hardness <= 0.0 {
        return 0;
    }
    let per_tick = speed / hardness / if harvest { 30.0 } else { 100.0 };
    if per_tick >= 1.0 {
        0
    } else {
        (1.0 / per_tick).ceil() as u32
    }
}

/// A pickaxe's speed by its tier (vanilla's `ToolMaterial`), its hotbar slot.
fn best_pickaxe(hotbar: &[Option<String>]) -> Option<(usize, f32)> {
    hotbar
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let name = s.as_deref()?.trim_start_matches("minecraft:");
            let speed: f32 = match name.strip_suffix("_pickaxe")? {
                "wooden" => 2.0,
                "stone" | "copper" => 4.0,
                "iron" => 6.0,
                "diamond" => 8.0,
                "netherite" => 9.0,
                "golden" => 12.0,
                _ => return None,
            };
            Some((i, speed))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

fn heading(name: &str) -> Option<Heading> {
    Some(match name {
        "north" => Heading::North,
        "south" => Heading::South,
        "east" => Heading::East,
        "west" => Heading::West,
        _ => return None,
    })
}

/// The plan a `mine` request asks for, from where it stands.
pub(super) fn plan(feet: [i32; 3], input: &Value) -> Result<Vec<Dig>, String> {
    let h = heading(input["heading"].as_str().unwrap_or("north"))
        .ok_or("heading is north, south, east or west")?;
    let num = |key: &str, default: i64, lo: i64, hi: i64| {
        input[key].as_i64().unwrap_or(default).clamp(lo, hi) as i32
    };
    match input["plan"].as_str().unwrap_or("branch") {
        "staircase" => {
            let level = input["level"]
                .as_i64()
                .ok_or("a staircase down to which level?")? as i32;
            if level >= feet[1] {
                return Err(format!("level {level} isn't below your feet ({})", feet[1]));
            }
            Ok(staircase(feet, h, level.max(feet[1] - 128)))
        }
        "branch" => Ok(branch_mine(
            feet,
            h,
            num("length", 24, 1, 128),
            num("spacing", 3, 0, 16),
            num("branch", 8, 0, 32),
            num("torch_every", 8, 0, 32),
        )),
        other => Err(format!("no plan {other:?}: staircase or branch")),
    }
}

impl Game<'_> {
    /// `ai-act` `mine`: starts one (replacing any), or `stop` it.
    pub(super) fn ai_mine(&mut self, uuid: u128, feet: [f64; 3], input: &Value) -> Value {
        if input["plan"] == "stop" {
            let had = MINES.with_borrow_mut(|m| m.remove(&uuid)).is_some();
            WALKS.with_borrow_mut(|w| w.remove(&uuid));
            return json!({ "ok": true, "was_mining": had });
        }
        let at = feet.map(|v| v.floor() as i32);
        let steps = match plan(at, input) {
            Ok(s) => s,
            Err(e) => return json!({ "error": e }),
        };
        let blocks = steps.iter().filter(|s| matches!(s, Dig::Break(_))).count();
        let torches = steps
            .iter()
            .filter(|s| matches!(s, Dig::Torch { .. }))
            .count();
        let mut known = Known::default();
        known.walked(at);
        MINES.with_borrow_mut(|m| {
            m.insert(
                uuid,
                Mine {
                    steps: steps.into(),
                    known,
                    digging: None,
                    walking: 0,
                    dug: HashMap::new(),
                    queued: HashSet::new(),
                    stopped: None,
                },
            )
        });
        json!({ "ok": true, "blocks_to_dig": blocks, "torches": torches })
    }

    /// What its mine has done, for `ai-status`.
    pub(super) fn ai_mine_status(uuid: u128) -> Value {
        MINES.with_borrow(|m| {
            m.get(&uuid).map_or(Value::Null, |m| {
                json!({
                    "steps_left": m.steps.len(),
                    "ores_dug": m.dug,
                    "ores_known": m.known.ores().len(),
                    "stopped": m.stopped,
                })
            })
        })
    }

    /// A tick of each AI player's mine: the block it digs, a step it walks, a torch.
    pub(super) fn tick_ai_mines(&mut self) {
        let ids: Vec<u128> = MINES.with_borrow(|m| {
            m.iter()
                .filter(|(_, m)| m.stopped.is_none())
                .map(|(u, _)| *u)
                .collect()
        });
        for uuid in ids {
            let Some((feet, hotbar, dead, creative)) = self
                .lan
                .as_ref()
                .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()))
                .map(|g| {
                    let hotbar: Vec<Option<String>> = g
                        .inventory
                        .iter()
                        .take(9)
                        .map(|s| s.as_ref().map(|s| s.item.to_string()))
                        .collect();
                    (g.position, hotbar, g.dead, g.creative())
                })
            else {
                MINES.with_borrow_mut(|m| m.remove(&uuid));
                continue;
            };
            // Falling or dead: the mine waits.
            if dead || FALL.with_borrow(|f| f.contains_key(&uuid)) {
                continue;
            }
            let stop = |why: String| {
                MINES.with_borrow_mut(|m| {
                    if let Some(m) = m.get_mut(&uuid) {
                        m.stopped = Some(why);
                    }
                });
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
            };
            let Some(step) =
                MINES.with_borrow(|m| m.get(&uuid).and_then(|m| m.steps.front().copied()))
            else {
                stop("done".into());
                continue;
            };
            let eye = [feet[0], feet[1] + 1.62, feet[2]];
            let cell_feet = feet.map(|v| v.floor() as i32);
            let facts = self.res.facts();
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let name = |p: [i32; 3]| facts.get(world.block(p[0], p[1], p[2])).name.to_string();
            let probe = |p: [i32; 3]| {
                let b = world.block(p[0], p[1], p[2]);
                let f = facts.get(b);
                let n = f.name.trim_start_matches("minecraft:");
                if facts.is_air(b) {
                    Cell::Air
                } else if n.ends_with("water") {
                    Cell::Water
                } else if n.ends_with("lava") {
                    Cell::Lava
                } else if f.hardness < 0.0 {
                    Cell::Unbreakable
                } else if matches!(
                    n,
                    "sand" | "red_sand" | "gravel" | "suspicious_sand" | "suspicious_gravel"
                ) || n.ends_with("concrete_powder")
                {
                    Cell::Falling
                } else if behaviours.is_solid(b) {
                    Cell::Solid
                } else {
                    Cell::Air
                }
            };
            match step {
                Dig::Break(p) => {
                    let c = [
                        f64::from(p[0]) + 0.5,
                        f64::from(p[1]) + 0.5,
                        f64::from(p[2]) + 0.5,
                    ];
                    let far = (0..3).map(|k| (c[k] - eye[k]).powi(2)).sum::<f64>().sqrt();
                    if probe(p) == Cell::Air {
                        exposed(uuid, p, eye, &name);
                        continue;
                    }
                    if far > REACH {
                        stop(format!("the block {p:?} is out of reach ({far:.1} blocks)"));
                        continue;
                    }
                    match danger(&probe, p, cell_feet) {
                        Some(Danger::Liquid(at, what)) => {
                            stop(format!(
                                "{what:?} at {at:?} behind the next block, {p:?}: left it whole"
                            ));
                            continue;
                        }
                        Some(Danger::Falls(at)) => {
                            stop(format!(
                                "sand or gravel at {at:?} would fall on the next block, {p:?}"
                            ));
                            continue;
                        }
                        Some(Danger::Unbreakable) => {
                            stop(format!("{p:?} can't be broken"));
                            continue;
                        }
                        None => {}
                    }
                    let digging = MINES.with_borrow(|m| m.get(&uuid).and_then(|m| m.digging));
                    let left = match digging {
                        Some((q, left)) if q == p => left,
                        _ => {
                            // A new block: its best pickaxe in hand, and the time it takes.
                            let pick = best_pickaxe(&hotbar);
                            if let Some((slot, _)) = pick
                                && let Some(host) = self.lan.as_mut()
                                && let Some(i) = host.hub.guests.iter().position(|g| g.uuid == uuid)
                            {
                                host.hub.guests.update(i, |g| g.selected = slot);
                            }
                            let hardness = self
                                .res
                                .facts()
                                .get(self.world.block(p[0], p[1], p[2]))
                                .hardness;
                            let speed = pick.map_or(1.0, |p| p.1);
                            // A pickaxe harvests what a player mines; soft ground (dirt, sand) a hand does.
                            let harvest = pick.is_some() || hardness <= 0.8;
                            if creative {
                                0
                            } else {
                                dig_ticks(hardness, speed, harvest)
                            }
                        }
                    };
                    if left > 0 {
                        MINES.with_borrow_mut(|m| {
                            if let Some(m) = m.get_mut(&uuid) {
                                m.digging = Some((p, left - 1));
                            }
                        });
                        continue;
                    }
                    let what = name(p);
                    let reply = self.ai_act(uuid, &json!({ "do": "break_block", "pos": p }));
                    if reply.get("error").is_some() {
                        stop(format!("breaking {p:?} was refused: {}", reply["error"]));
                        continue;
                    }
                    MINES.with_borrow_mut(|m| {
                        if let Some(m) = m.get_mut(&uuid) {
                            m.digging = None;
                            if horizon_client::ai_mining::ore_worth(&what).is_some() {
                                *m.dug.entry(what.clone()).or_default() += 1;
                            }
                        }
                    });
                    let facts = self.res.facts();
                    let world = &self.world;
                    let name =
                        |p: [i32; 3]| facts.get(world.block(p[0], p[1], p[2])).name.to_string();
                    exposed(uuid, p, eye, &name);
                }
                Dig::Walk(p) => {
                    let target = [
                        f64::from(p[0]) + 0.5,
                        f64::from(p[1]),
                        f64::from(p[2]) + 0.5,
                    ];
                    let (dx, dz) = (target[0] - feet[0], target[2] - feet[2]);
                    if dx * dx + dz * dz < 0.35 * 0.35 && (feet[1] - target[1]).abs() < 0.5 {
                        MINES.with_borrow_mut(|m| {
                            if let Some(m) = m.get_mut(&uuid) {
                                m.steps.pop_front();
                                m.walking = 0;
                                m.known.walked(p);
                            }
                        });
                        WALKS.with_borrow_mut(|w| w.remove(&uuid));
                        continue;
                    }
                    let walked = MINES.with_borrow_mut(|m| {
                        m.get_mut(&uuid).map_or(0, |m| {
                            m.walking += 1;
                            m.walking
                        })
                    });
                    if walked > STUCK {
                        stop(format!("stuck on the way to {p:?}"));
                        continue;
                    }
                    if dx * dx + dz * dz < 0.3 * 0.3 {
                        // Over the step down but its body still on the edge: to the middle of the block, so it
                        // drops (a walk stops short of that).
                        WALKS.with_borrow_mut(|w| w.remove(&uuid));
                        super::ai_body::want_walk(uuid, [dx, dz]);
                    } else {
                        WALKS.with_borrow_mut(|w| w.insert(uuid, target));
                    }
                }
                Dig::Torch { at, .. } => {
                    if hotbar
                        .iter()
                        .any(|s| s.as_deref() == Some("minecraft:torch"))
                        && probe(at) == Cell::Air
                    {
                        let _ = self.ai_act(
                            uuid,
                            &json!({ "do": "place_block", "pos": at, "item": "minecraft:torch" }),
                        );
                    }
                    MINES.with_borrow_mut(|m| {
                        if let Some(m) = m.get_mut(&uuid) {
                            m.steps.pop_front();
                        }
                    });
                }
            }
        }
    }
}

/// A block it broke (or found air): the step done, what the new air shows, and the ores it shows within
/// reach queued first, their veins as it finds them.
fn exposed(uuid: u128, p: [i32; 3], eye: [f64; 3], name: &dyn Fn([i32; 3]) -> String) {
    let eye_cell = eye.map(|v| v.floor() as i32);
    MINES.with_borrow_mut(|m| {
        let Some(m) = m.get_mut(&uuid) else { return };
        if m.steps.front() == Some(&Dig::Break(p)) {
            m.steps.pop_front();
        }
        m.known.reveal(p, eye_cell, name);
        let near: Vec<[i32; 3]> = m
            .known
            .ores()
            .into_iter()
            .filter(|(q, _)| {
                let c = [
                    f64::from(q[0]) + 0.5,
                    f64::from(q[1]) + 0.5,
                    f64::from(q[2]) + 0.5,
                ];
                (0..3).map(|k| (c[k] - eye[k]).powi(2)).sum::<f64>().sqrt() <= REACH
            })
            .flat_map(|(q, _)| m.known.vein(q))
            .collect();
        for q in near.into_iter().rev() {
            if m.queued.insert(q) {
                m.steps.push_front(Dig::Break(q));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digging_takes_vanillas_ticks() {
        // Stone (1.5) by hand: no harvest, 150 ticks; with a wooden pickaxe 23, an iron one 8, a diamond 6.
        assert_eq!(dig_ticks(1.5, 1.0, false), 150);
        assert_eq!(dig_ticks(1.5, 2.0, true), 23);
        assert_eq!(dig_ticks(1.5, 6.0, true), 8);
        assert_eq!(dig_ticks(1.5, 8.0, true), 6);
        // Deepslate (3) with iron: 15; dirt (0.5) by hand: 15; a torch (0): at once.
        assert_eq!(dig_ticks(3.0, 6.0, true), 15);
        assert_eq!(dig_ticks(0.5, 1.0, true), 15);
        assert_eq!(dig_ticks(0.0, 1.0, false), 0);
    }

    #[test]
    fn it_takes_its_best_pickaxe() {
        let bar = |names: &[&str]| -> Vec<Option<String>> {
            names
                .iter()
                .map(|n| (!n.is_empty()).then(|| format!("minecraft:{n}")))
                .collect()
        };
        assert_eq!(
            best_pickaxe(&bar(&["stone_sword", "", "wooden_pickaxe", "iron_pickaxe"])),
            Some((3, 6.0))
        );
        assert_eq!(best_pickaxe(&bar(&["dirt", "iron_shovel"])), None);
    }

    #[test]
    fn a_plan_is_checked() {
        let at = [0, 64, 0];
        assert!(plan(at, &json!({ "plan": "staircase", "level": 70 })).is_err());
        assert!(
            plan(
                at,
                &json!({ "plan": "staircase", "heading": "up", "level": 10 })
            )
            .is_err()
        );
        let stairs = plan(
            at,
            &json!({ "plan": "staircase", "heading": "east", "level": 60 }),
        )
        .unwrap();
        assert_eq!(
            stairs.iter().filter(|s| matches!(s, Dig::Walk(_))).count(),
            4
        );
        assert_eq!(stairs.last(), Some(&Dig::Walk([4, 60, 0])));
        let branch = plan(
            at,
            &json!({ "length": 6, "spacing": 3, "branch": 2, "torch_every": 3 }),
        )
        .unwrap();
        assert_eq!(
            branch
                .iter()
                .filter(|s| matches!(s, Dig::Torch { .. }))
                .count(),
            2
        );
    }
}
