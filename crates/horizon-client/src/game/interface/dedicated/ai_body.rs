//! The server's AI player's body, on the control endpoint (`horizon-server`'s `ai_player.rs` drives it):
//!
//! - `ai-join {"uuid", "name", "properties"}`: it joins at the next tick as a player with no connection
//!   (`GuestKind::Ai`): in everyone's Tab list and world, mobs and spawning see it, its file is saved.
//! - `ai-profile {"uuid", "name"?, "properties"?}`: its skin (the signed `textures` property) or name,
//!   changed on the fly: the others are sent it again, as SkinsRestorer's refresh does.
//! - `ai-leave {"uuid"}`: it leaves, saved as a leaving player is.
//! - `ai-status {"uuid"}`: where it is and how it is.
//! - `ai-act {"uuid", "do", ...}`: what its body does. `go_to` walks there (a step each tick at a player's
//!   walking pace, up one block or down three, as a move packet of a player's is taken); `look_at` turns its
//!   head; `break_block`, `place_block` (an item of its hotbar, on the face toward it), `attack` and `use_item`
//!   go through the game's own path for a player's action, with its reach and rules; `stop` stands still.
//! - `ai-act {"do": "plan_build", "build": {...}, "direction": "up"}`: a build of the builder's, laid out in
//!   layers its hands can place (up, down from a ceiling, or toward a side) with what it takes, whole and per
//!   layer; `build` then places it block by block from its hotbar, walking near as it must, a layer at a time.
//!   A block it can't walk near enough to it climbs to: a pillar under its feet of scaffolding (or, without
//!   any, of dirt or cobblestone of its hotbar), as a player jumps and places; one it can't reach so either
//!   is set by script, and said so.
//! - `ai-act {"do": "craft", "item", "count", "pos"}`: crafts as a player does, through the recipe book and
//!   a shift-click on the result, in its inventory's grid or at the crafting table at `pos`.
//! - `ai-act {"do": "set_reflexes", "rules": [...]}` (or `"preset": "survivor"`) and `use_reflex` (`reflex`
//!   with an `entity` to force one now, or `rule` with `enabled`): its reflexes, run every tick from a pass
//!   of its reaction rays (`ai_vision`, with their error), the first rule that fires acting (`ai_reflex`).
use super::Game;
use horizon_protocol::packets::login::Property;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

/// A player's walking speed, blocks a tick (`Player` walking at 0.1 with its attribute's 4.317 blocks/s).
const WALK: f64 = 4.317 / 20.0;
/// The most blocks one hand build may have.
const HAND_BUILD_BLOCKS: usize = 4096;
/// Tries of a block the world refuses before a script sets it.
const PLACE_TRIES: u32 = 3;
/// Ticks a walk may get no nearer before it is given up.
const WALK_STALLS: u32 = 40;
/// Ticks a pillar's jump has to take it a block up (a jump lands in 12).
const PILLAR_JUMP: u32 = 14;
/// Ticks a dead AI player waits before it respawns.
const RESPAWN_AFTER: u32 = 20;
/// How far it drops to a lower ground on its own.
const DROP: i32 = 3;

/// Ticks between two blocks its hands place (a player's right click repeats every 4).
const PLACE_EVERY: u32 = 4;
/// How near it stands to place (a player's reach is 4.5).
const PLACE_REACH: f64 = 4.0;

/// A layered build an AI player has planned, and how far its hands are.
struct Building {
    layers: Vec<horizon_client::builder::layers::Layer>,
    layer: usize,
    next: usize,
    placing: bool,
    wait: u32,
    /// What stopped it, for `ai-status`.
    stuck: Option<String>,
    /// Blocks of its pillars, and the blocks a script set for it.
    pillared: usize,
    by_script: usize,
    /// It walked toward the block now due and is still far.
    walked: bool,
    /// What its hands last got back, placing (for its status).
    last: Option<String>,
    /// Tries of the block now due that the world refused (its own body in the way, a mob).
    fails: u32,
    /// The block under its feet as its pillar's jump began, and the ticks since.
    pillar: Option<([i32; 3], u32)>,
    /// A block in the cell now due that a hand cannot place into (leaves, a log) it is breaking first, and
    /// the ticks left.
    clearing: Option<([i32; 3], u32)>,
    /// Blocks it broke out of the way.
    cleared: usize,
}

/// An AI player's reflexes and what they keep between ticks.
struct Reflexes {
    rules: Vec<horizon_client::ai_reflex::Rule>,
    off: std::collections::HashSet<usize>,
    /// A reflex the model forces, done on the next tick it can act.
    forced: Option<(horizon_client::ai_reflex::Do, Option<i32>)>,
    noise: horizon_client::ai_vision::Noise,
    /// What they did last, for `ai-status`.
    last: Option<String>,
}

/// How far its reaction rays reach.
const REACT_RANGE: f64 = 32.0;
/// A jump's first speed up, and gravity and drag a tick (a player's).
const JUMP: f64 = 0.42;

thread_local! {
    static REFLEXES: RefCell<HashMap<u128, Reflexes>> = RefCell::new(HashMap::new());
    static BUILDS: RefCell<HashMap<u128, Building>> = RefCell::new(HashMap::new());
    /// Where each AI player walks to (by uuid).
    pub(super) static WALKS: RefCell<HashMap<u128, [f64; 3]>> = RefCell::new(HashMap::new());
    /// Each AI player's speed up and whether it stands, kept between ticks as a client keeps them.
    static PHYS: RefCell<HashMap<u128, (f64, bool)>> = RefCell::new(HashMap::new());
    /// What its walk, reflexes and hands want of its body this tick: a walk and a jump.
    static WANT: RefCell<HashMap<u128, ([f64; 2], bool)>> = RefCell::new(HashMap::new());
    /// How far each AI player has fallen since it last stood, and the water its bucket clutch left (to take
    /// back once it stands).
    pub(super) static FALL: RefCell<HashMap<u128, (f64, Option<[i32; 3]>)>> = RefCell::new(HashMap::new());
    /// Where each walking AI player was when its walk last got nearer, and the ticks since.
    static WALK_STALL: RefCell<HashMap<u128, ([f64; 3], f64, u32)>> = RefCell::new(HashMap::new());
    /// Each walk's way: the cell it heads for, and the cells on the way still to pass.
    static ROUTES: RefCell<HashMap<u128, ([i32; 3], std::collections::VecDeque<[i32; 3]>)>> =
        RefCell::new(HashMap::new());
    /// Ticks each dead AI player has lain dead.
    static DEAD: RefCell<HashMap<u128, u32>> = RefCell::new(HashMap::new());
    /// Ticks left of a food or a potion it started on: the server finishes the use (32 ticks for most), and
    /// a use begun again before would start it over.
    static USING: RefCell<HashMap<u128, u32>> = RefCell::new(HashMap::new());
    /// How its last place_block clicked (the block against, the face, the eye, the slot), for a build's
    /// report of a place that did not take.
    static LAST_PLACE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The yaw and pitch from `eye` to `at`, vanilla's degrees (yaw 0 is +Z, 90 is -X).
pub(super) fn look(eye: [f64; 3], at: [f64; 3]) -> (f32, f32) {
    let d = [at[0] - eye[0], at[1] - eye[1], at[2] - eye[2]];
    let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
    let yaw = (-d[0].atan2(d[2])).to_degrees() as f32;
    let pitch = (-d[1].atan2(flat)).to_degrees() as f32;
    (yaw, pitch)
}

/// A player's body for a tick, as its client moves it (the AI player has no client): `want` is the walk
/// this tick (blocks, horizontal), `jump` starts a jump from the ground. A wall stops the walk; a step of one
/// block is jumped (as a player's client does, holding forward into it); gravity and drag pull it down;
/// it won't walk off a drop deeper than `DROP`. Its new feet, speed up and whether it stands.
pub(super) fn physics(
    at: [f64; 3],
    vy: f64,
    on_ground: bool,
    want: [f64; 2],
    jump: bool,
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> ([f64; 3], f64, bool) {
    physics_in(at, vy, on_ground, want, jump, false, solid)
}

/// [`physics`], `in_web` when its body is in a cobweb: `WebBlock.entityInside`'s `makeStuckInBlock`, the move
/// a quarter across and a twentieth down, its speed gone after.
pub(super) fn physics_in(
    at: [f64; 3],
    vy: f64,
    on_ground: bool,
    want: [f64; 2],
    jump: bool,
    in_web: bool,
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> ([f64; 3], f64, bool) {
    let want = if in_web {
        [want[0] * 0.25, want[1] * 0.25]
    } else {
        want
    };
    let vy = if in_web { vy * f64::from(0.05_f32) } else { vy };
    const HALF: f64 = 0.3;
    const HEIGHT: f64 = 1.8;
    let (mut p, mut vy, mut ground) = (at, vy, on_ground);
    // The cells a body at `p` fills.
    let free = |p: [f64; 3]| {
        let (y0, y1) = (
            (p[1] + 1e-6).floor() as i32,
            (p[1] + HEIGHT - 1e-6).floor() as i32,
        );
        [(-HALF, -HALF), (-HALF, HALF), (HALF, -HALF), (HALF, HALF)]
            .iter()
            .all(|(dx, dz)| {
                let (bx, bz) = ((p[0] + dx).floor() as i32, (p[2] + dz).floor() as i32);
                (y0..=y1).all(|y| !solid(bx, y, bz))
            })
    };
    let under = |p: [f64; 3], depth: i32| {
        let y = (p[1] - 1e-6).floor() as i32;
        (0..depth).any(|d| {
            [(-HALF, -HALF), (-HALF, HALF), (HALF, -HALF), (HALF, HALF)]
                .iter()
                .any(|(dx, dz)| {
                    solid(
                        (p[0] + dx).floor() as i32,
                        y - d,
                        (p[2] + dz).floor() as i32,
                    )
                })
        })
    };
    if jump && ground {
        vy = JUMP;
        ground = false;
    }
    if want != [0.0, 0.0] {
        let next = [p[0] + want[0], p[1], p[2] + want[1]];
        if free(next) && (!ground || under(next, DROP)) {
            p = next;
        } else if ground
            && !free(next)
            && free([next[0], p[1] + 1.0, next[2]])
            && free([p[0], p[1] + 1.0, p[2]])
        {
            // A step: jump it.
            vy = JUMP;
            ground = false;
        }
    }
    if ground && !under(p, 1) {
        ground = false;
        vy = 0.0;
    }
    if !ground {
        let ny = p[1] + vy;
        // The highest block it passes the top of this tick, falling: it lands there.
        let landing = (vy <= 0.0)
            .then(|| {
                let (from, to) = ((p[1] - 1e-6).floor() as i32, (ny - 1e-6).floor() as i32);
                (to..=from)
                    .rev()
                    .find(|y| under([p[0], f64::from(*y) + 1.0, p[2]], 1))
            })
            .flatten();
        if let Some(y) = landing {
            p[1] = f64::from(y) + 1.0;
            vy = 0.0;
            ground = true;
        } else if vy > 0.0 && !free([p[0], ny, p[2]]) {
            vy = 0.0;
        } else {
            p[1] = ny;
        }
        if !ground {
            vy = (vy - 0.08) * 0.98;
        }
    }
    (p, vy, ground)
}

/// A walk of `by` (blocks) this tick for its body, a walk's pace at most.
pub(super) fn want_walk(uuid: u128, by: [f64; 2]) {
    let flat = (by[0] * by[0] + by[1] * by[1]).sqrt();
    let k = if flat > WALK { WALK / flat } else { 1.0 };
    WANT.with_borrow_mut(|w| w.entry(uuid).or_default().0 = [by[0] * k, by[1] * k]);
}

/// Whether a block stops a body: it has a collision shape (a cobweb, grass or a torch has none); one whose
/// shape depends on the world (a fence, a wall) by its solid flag.
pub(super) fn blocks(
    behaviours: &horizon_world::level::Behaviours,
    state: horizon_world::registry::BlockStateId,
) -> bool {
    match behaviours.collision_shape(state) {
        Some(shape) => !shape.is_empty(),
        None => behaviours.is_solid(state),
    }
}

/// A uuid as the server writes it: 32 hex digits, dashes or not.
pub(super) fn parse_uuid(text: &str) -> Option<u128> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32)
        .then(|| u128::from_str_radix(&hex, 16).ok())
        .flatten()
}

/// Profile properties from JSON: `[{"name", "value", "signature"?}]`, at most 16.
pub(super) fn parse_properties(value: &Value) -> Result<Vec<Property>, String> {
    let list = value.as_array().ok_or("properties are a list")?;
    if list.len() > 16 {
        return Err("at most 16 properties".into());
    }
    list.iter()
        .map(|p| {
            Ok(Property {
                name: p["name"]
                    .as_str()
                    .ok_or("a property has a name")?
                    .to_owned(),
                value: p["value"]
                    .as_str()
                    .ok_or("a property has a value")?
                    .to_owned(),
                signature: p["signature"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

impl Game<'_> {
    pub(super) fn ai_request(&mut self, verb: &str, rest: &str) -> Value {
        let input: Value = match serde_json::from_str(rest) {
            Ok(v) => v,
            Err(e) => return json!({ "error": format!("not JSON: {e}") }),
        };
        let Some(uuid) = input["uuid"].as_str().and_then(parse_uuid) else {
            return json!({ "error": "no uuid" });
        };
        if verb == "ai-status" {
            let mut status = self.ai_request("ai-status-body", rest);
            if status["placed"] == true && status["dead"] == false {
                status["sees"] = json!(self.ai_sees(uuid));
            }
            return status;
        }
        let Some(host) = self.lan.as_mut() else {
            return json!({ "error": "the server isn't open" });
        };
        let hub = &mut host.hub;
        match verb {
            "ai-join" => {
                let Some(name) = input["name"].as_str() else {
                    return json!({ "error": "no name" });
                };
                let properties = match input.get("properties") {
                    Some(p) => match parse_properties(p) {
                        Ok(p) => p,
                        Err(e) => return json!({ "error": e }),
                    },
                    None => Vec::new(),
                };
                if hub.ai_join(uuid, name.to_owned(), properties) {
                    json!({ "ok": true, "joining": true })
                } else {
                    json!({ "error": "a player of that uuid or name is here, or the name isn't a player's" })
                }
            }
            "ai-profile" => {
                let name = input["name"].as_str().map(str::to_owned);
                let properties = match input.get("properties") {
                    Some(p) => match parse_properties(p) {
                        Ok(p) => Some(p),
                        Err(e) => return json!({ "error": e }),
                    },
                    None => None,
                };
                if hub.set_ai_profile(uuid, name, properties) {
                    json!({ "ok": true })
                } else {
                    json!({ "error": "no AI player of that uuid here, or the name isn't a player's" })
                }
            }
            "ai-leave" => {
                if hub.ai_leave(uuid) {
                    json!({ "ok": true })
                } else {
                    json!({ "error": "no AI player of that uuid here" })
                }
            }
            "ai-act" => return self.ai_act(uuid, &input),
            "ai-status-body" => match hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()) {
                Some(g) => json!({
                    "ok": true,
                    "name": g.name,
                    "placed": g.placed,
                    "dimension": g.dimension,
                    "position": g.position,
                    "yaw": g.yaw,
                    "pitch": g.pitch,
                    "health": g.health,
                    "food": g.food,
                    "dead": g.dead,
                    "game_mode": g.game_mode,
                    "reflex": REFLEXES.with_borrow(|m| m.get(&uuid).map(|s| json!({
                        "rules": s.rules.len(),
                        "off": s.off.iter().collect::<Vec<_>>(),
                        "last": s.last,
                    }))),
                    "mine": Self::ai_mine_status(uuid),
                    "build": BUILDS.with_borrow(|b| b.get(&uuid).map(|b| json!({
                        "placing": b.placing,
                        "layer": b.layer,
                        "layers": b.layers.len(),
                        "placed_in_layer": b.next,
                        "layer_materials": b.layers.get(b.layer).map(|l| &l.materials),
                        "stuck": b.stuck,
                        "pillared": b.pillared,
                        "set_by_script": b.by_script,
                        "cleared": b.cleared,
                        "last": b.last,
                    }))),
                }),
                None => json!({ "ok": true, "here": false }),
            },
            _ => json!({ "error": format!("unknown request {verb:?}") }),
        }
    }
}

impl Game<'_> {
    /// Walks the AI players a step each (`poll_server_control`, every tick).
    pub(super) fn tick_ai_bodies(&mut self) {
        self.tick_ai_reflexes();
        self.tick_ai_mines();
        let builders: Vec<u128> = BUILDS.with_borrow(|b| {
            b.iter()
                .filter(|(_, b)| b.placing)
                .map(|(u, _)| *u)
                .collect()
        });
        for uuid in builders {
            self.tick_ai_build(uuid);
        }
        let walks: Vec<(u128, [f64; 3])> =
            WALKS.with_borrow(|w| w.iter().map(|(u, t)| (*u, *t)).collect());
        for (uuid, target) in walks {
            let Some(from) = self
                .lan
                .as_ref()
                .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()))
                .map(|g| g.position)
            else {
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
                continue;
            };
            // Its way there, found once (again when it strays from it), round walls and builds.
            let goal = target.map(|v| v.floor() as i32);
            let cell = [
                from[0].floor() as i32,
                (from[1] + 1e-6).floor() as i32,
                from[2].floor() as i32,
            ];
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
            let stray = ROUTES.with_borrow(|r| {
                r.get(&uuid).is_none_or(|(g, way)| {
                    *g != goal
                        || way.front().is_some_and(|w| {
                            (f64::from(w[0]) + 0.5 - from[0]).abs()
                                + (f64::from(w[2]) + 0.5 - from[2]).abs()
                                > 3.0
                        })
                })
            });
            if stray {
                let way = super::ai_path::route(cell, goal, &solid).unwrap_or_default();
                ROUTES.with_borrow_mut(|r| r.insert(uuid, (goal, way.into())));
            }
            // The next cell of its way, passed once it stands in it.
            let aim = ROUTES.with_borrow_mut(|r| {
                let (_, way) = r.get_mut(&uuid)?;
                while let Some(w) = way.front()
                    && (f64::from(w[0]) + 0.5 - from[0]).abs() < 0.35
                    && (f64::from(w[2]) + 0.5 - from[2]).abs() < 0.35
                    && (f64::from(w[1]) - from[1]).abs() < 0.6
                {
                    way.pop_front();
                }
                way.front().map(|w| (*w, way.len()))
            });
            let (ax, az, left) = match aim {
                Some((w, n)) => (f64::from(w[0]) + 0.5, f64::from(w[2]) + 0.5, n),
                None => (target[0], target[2], 0),
            };
            let (dx, dz) = (ax - from[0], az - from[2]);
            let flat = (dx * dx + dz * dz).sqrt();
            // A walk that gets no nearer for a while (a wall, a drop it won't take) is given up.
            let progress = flat + left as f64;
            let stalled = WALK_STALL.with_borrow_mut(|s| {
                let e = s.entry(uuid).or_insert((target, progress, 0));
                if e.0 != target || progress < e.1 - 0.05 {
                    *e = (target, progress, 0);
                } else {
                    e.2 += 1;
                }
                e.2 > WALK_STALLS
            });
            if (left == 0 && flat < 0.3) || stalled {
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
                WALK_STALL.with_borrow_mut(|s| s.remove(&uuid));
                ROUTES.with_borrow_mut(|r| r.remove(&uuid));
                continue;
            }
            if flat < 1e-6 {
                continue;
            }
            let k = WALK.min(flat) / flat;
            WANT.with_borrow_mut(|w| {
                let want = w.entry(uuid).or_default();
                if want.0 == [0.0, 0.0] {
                    want.0 = [dx * k, dz * k];
                }
            });
        }
        // Its body moves once a tick, as its client would.
        // A dead AI player asks to respawn a second after, as a player clicks Respawn (and at once when it
        // joined dead: its file says it died last time).
        let dead: Vec<(u128, u32)> = self.lan.as_ref().map_or(Vec::new(), |h| {
            h.hub
                .guests
                .iter()
                .filter(|g| g.is_ai() && g.placed && g.dead)
                .map(|g| (g.uuid, g.conn))
                .collect()
        });
        DEAD.with_borrow_mut(|d| d.retain(|u, _| dead.iter().any(|(v, _)| v == u)));
        for (uuid, conn) in dead {
            let lain = DEAD.with_borrow_mut(|d| {
                let n = d.entry(uuid).or_insert(0);
                *n += 1;
                *n
            });
            if lain == RESPAWN_AFTER {
                self.guest_respawn(conn);
                PHYS.with_borrow_mut(|m| m.remove(&uuid));
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
            }
        }
        let bodies: Vec<(u128, [f64; 3], f32, f32, bool, bool)> =
            self.lan.as_ref().map_or(Vec::new(), |h| {
                h.hub
                    .guests
                    .iter()
                    .filter(|g| g.is_ai() && g.placed)
                    .map(|g| (g.uuid, g.position, g.yaw, g.pitch, g.on_ground, g.dead))
                    .collect()
            });
        let wants = WANT.with_borrow_mut(std::mem::take);
        for (uuid, at, yaw, pitch, on_ground, dead) in bodies {
            if dead {
                PHYS.with_borrow_mut(|m| m.remove(&uuid));
                continue;
            }
            let (want, jump) = wants.get(&uuid).copied().unwrap_or_default();
            let (vy, ground) = PHYS
                .with_borrow(|m| m.get(&uuid).copied())
                .unwrap_or((0.0, on_ground));
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
            let vy_before = vy;
            let facts = self.res.facts();
            let in_web = (0..2).any(|dy| {
                let b = world.block(
                    at[0].floor() as i32,
                    (at[1] + 0.9 * f64::from(dy)).floor() as i32,
                    at[2].floor() as i32,
                );
                &*facts.get(b).name == "minecraft:cobweb"
            });
            let (next, mut vy, ground) = physics_in(at, vy, ground, want, jump, in_web, &solid);
            if in_web {
                vy = 0.0;
            }
            PHYS.with_borrow_mut(|m| m.insert(uuid, (vy, ground)));
            self.tick_ai_clutch(uuid, at, next, vy_before, ground);
            if next == at && ground == on_ground {
                continue;
            }
            // It faces where it walks.
            let yaw = if want != [0.0, 0.0] {
                (-want[0].atan2(want[1])).to_degrees() as f32
            } else {
                yaw
            };
            if let Some(host) = self.lan.as_mut() {
                host.hub.ai_move(uuid, next, (yaw, pitch), ground);
            }
        }
    }

    /// The mobs and flying projectiles within its reaction range of `eye`, as its reaction rays may see them.
    fn ai_seen(&self, eye: [f64; 3], own_id: i32) -> Vec<horizon_client::ai_vision::Seen> {
        use horizon_client::ai_vision::Seen;
        let mut seen = Vec::new();
        for m in self
            .mobs
            .iter()
            .filter(|m| !m.removed && m.id as i32 != own_id)
        {
            let p = [m.position.x, m.position.y, m.position.z];
            if (0..3).any(|k| (p[k] - eye[k]).abs() > REACT_RANGE) {
                continue;
            }
            let (w, h) = (f64::from(m.width()) / 2.0, f64::from(m.height()));
            seen.push(Seen {
                id: m.id as i32,
                kind: m.kind.id.to_string(),
                lo: [p[0] - w, p[1], p[2] - w],
                hi: [p[0] + w, p[1] + h, p[2] + w],
                velocity: [m.velocity.x, m.velocity.y, m.velocity.z],
            });
        }
        // The other players, by name.
        for g in self.lan.iter().flat_map(|h| h.hub.guests.iter()) {
            if !g.placed || g.dead || g.entity_id == own_id || g.spectator() {
                continue;
            }
            let p = g.position;
            if (0..3).any(|k| (p[k] - eye[k]).abs() > REACT_RANGE) {
                continue;
            }
            seen.push(Seen {
                id: g.entity_id,
                kind: format!("player {}", g.name),
                lo: [p[0] - 0.3, p[1], p[2] - 0.3],
                hi: [p[0] + 0.3, p[1] + 1.8, p[2] + 0.3],
                velocity: [
                    p[0] - g.previous_position[0],
                    p[1] - g.previous_position[1],
                    p[2] - g.previous_position[2],
                ],
            });
        }
        for pr in self.creatures.projectiles.iter().filter(|p| !p.stuck) {
            let p = [pr.position.x, pr.position.y, pr.position.z];
            if (0..3).any(|k| (p[k] - eye[k]).abs() > REACT_RANGE) {
                continue;
            }
            seen.push(Seen {
                id: pr.id as i32,
                kind: pr.entity_type().to_owned(),
                lo: [p[0] - 0.25, p[1], p[2] - 0.25],
                hi: [p[0] + 0.25, p[1] + 0.5, p[2] + 0.25],
                velocity: [pr.velocity.x, pr.velocity.y, pr.velocity.z],
            });
        }
        seen
    }

    /// Its sight in words for the model's turn: what its rays see near (a projectile coming at it first),
    /// and the ground a few blocks ahead.
    fn ai_sees(&self, uuid: u128) -> Vec<String> {
        use horizon_client::ai_sight_summary::{ground_ahead, summary};
        use horizon_client::ai_vision::{Noise, grid, react, sphere};
        let Some((feet, yaw, pitch, own_id)) = self
            .lan
            .as_ref()
            .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()))
            .map(|g| (g.position, g.yaw, g.pitch, g.entity_id))
        else {
            return Vec::new();
        };
        let eye = [feet[0], feet[1] + 1.62, feet[2]];
        let seen = self.ai_seen(eye, own_id);
        let behaviours = self.res.behaviours();
        let world = &self.world;
        let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
        let mut rays = grid(
            f64::from(yaw),
            f64::from(pitch),
            90.0,
            16,
            9,
            &[(REACT_RANGE, 1)],
        );
        rays.extend(sphere(64, REACT_RANGE));
        let sightings = react(eye, &rays, &seen, &solid, 1.0, &mut Noise::new(uuid as u64));
        // Coming at it: a projectile whose way passes within a body's width of its eye, and when.
        let incoming: Vec<(i32, f64)> = sightings
            .iter()
            .filter(|s| {
                s.kind.contains("arrow")
                    || s.kind.contains("ball")
                    || s.kind.contains("trident")
                    || s.kind.contains("charge")
            })
            .filter_map(|s| {
                let v = s.velocity;
                let speed2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
                if speed2 < 1e-4 {
                    return None;
                }
                let d = [
                    eye[0] - s.center[0],
                    eye[1] - s.center[1],
                    eye[2] - s.center[2],
                ];
                let t = (d[0] * v[0] + d[1] * v[1] + d[2] * v[2]) / speed2;
                let miss2 = (0..3).map(|k| (d[k] - v[k] * t).powi(2)).sum::<f64>();
                (t > 0.0 && miss2 < 1.0).then_some((s.id, t))
            })
            .collect();
        let mut lines = summary(eye, f64::from(yaw), &sightings, &incoming, 8);
        // The ground three blocks ahead.
        let rad = f64::from(yaw).to_radians();
        let (x, z) = (
            (feet[0] - rad.sin() * 3.0).floor() as i32,
            (feet[2] + rad.cos() * 3.0).floor() as i32,
        );
        let top = feet[1].floor() as i32;
        let facts = self.res.facts();
        let mut drop = None;
        let mut liquid: Option<String> = None;
        for d in 0..24 {
            let b = world.block(x, top - 1 - d, z);
            let name = facts.get(b).name.clone();
            if name.ends_with("water") || name.ends_with("lava") {
                drop = Some(f64::from(d));
                liquid = Some(name.to_string());
                break;
            }
            if blocks(behaviours, b) {
                drop = Some(f64::from(d));
                break;
            }
        }
        lines.extend(ground_ahead(drop, liquid.as_deref()));
        lines
    }

    /// Its fall, a tick of it: how far it has come, and the clutch that saves it (water, a wind charge, a
    /// cobweb, slime, a boat or hay under it, at the last tick its reach allows); its water back once it
    /// stands.
    fn tick_ai_clutch(&mut self, uuid: u128, at: [f64; 3], next: [f64; 3], vy: f64, ground: bool) {
        use horizon_client::ai_clutch::{Clutch, Ground, Kit, clutch};
        let (fallen, water) = FALL
            .with_borrow(|f| f.get(&uuid).copied())
            .unwrap_or((0.0, None));
        if ground && next[1] >= at[1] {
            // Standing: its fall over, its bucket back from the water it stands in.
            if FALL.with_borrow_mut(|f| f.remove(&uuid)).is_some()
                && let Some(cell) = water
            {
                let _ = self.ai_act(
                    uuid,
                    &json!({ "do": "use_item", "item": "minecraft:bucket", "at": [
                        f64::from(cell[0]) + 0.5, f64::from(cell[1]) + 0.1, f64::from(cell[2]) + 0.5
                    ] }),
                );
            }
            return;
        }
        FALL.with_borrow_mut(|f| f.insert(uuid, (fallen + (at[1] - next[1]).max(0.0), water)));
        // `vy` is its speed down this tick (it landed at its end, maybe: its hands act first all the same).
        if vy >= 0.0 || water.is_some() {
            return;
        }
        // The ground below, as far as its sight reaches down; from where the server has it now (its move this
        // tick comes after its hands, as a client clicks and then moves).
        let (x, z) = (at[0].floor() as i32, at[2].floor() as i32);
        let top = (at[1] - 1e-6).floor() as i32;
        let behaviours = self.res.behaviours();
        let facts = self.res.facts();
        let found = (0..64).map(|d| top - d).find_map(|y| {
            let b = self.world.block(x, y, z);
            let name = facts.get(b).name.clone();
            if name.ends_with("water") {
                Some((y, Ground::Water))
            } else if name.ends_with("lava") {
                Some((y, Ground::Lava))
            } else if blocks(behaviours, b) {
                Some((y, Ground::Solid))
            } else {
                None
            }
        });
        let (floor, kind) = found.unwrap_or((top - 64, Ground::Unseen));
        let height = at[1] - f64::from(floor + 1);
        let hotbar: Vec<String> = self
            .lan
            .as_ref()
            .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid))
            .map(|g| {
                g.inventory
                    .iter()
                    .take(9)
                    .flatten()
                    .map(|s| s.item.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let has = |name: &str| hotbar.iter().any(|h| h == name);
        let boat = hotbar
            .iter()
            .find(|h| h.ends_with("_boat") || h.ends_with("_raft"))
            .cloned();
        let kit = Kit {
            water_bucket: has("minecraft:water_bucket"),
            wind_charge: has("minecraft:wind_charge"),
            cobweb: has("minecraft:cobweb"),
            hay: has("minecraft:hay_block"),
            slime: has("minecraft:slime_block"),
            boat: boat.is_some(),
            ender_pearl: false,
            mace: has("minecraft:mace"),
        };
        let below = [at[0], f64::from(floor) + 1.0, at[2]];
        let on_top = [x, floor + 1, z];
        let reply = match clutch(fallen, height, vy, kind, kit) {
            Clutch::WaterBucket => {
                let reply = self.ai_act(
                    uuid,
                    &json!({ "do": "use_item", "item": "minecraft:water_bucket", "at": below }),
                );
                if reply.get("error").is_none() {
                    FALL.with_borrow_mut(|f| {
                        f.entry(uuid).or_insert((fallen, None)).1 = Some(on_top);
                    });
                }
                reply
            }
            Clutch::WindCharge => self.ai_act(
                uuid,
                &json!({ "do": "use_item", "item": "minecraft:wind_charge", "at": below }),
            ),
            Clutch::PlaceBoat => self.ai_act(
                uuid,
                &json!({ "do": "use_item", "item": boat, "at": below }),
            ),
            Clutch::PlaceCobweb | Clutch::PlaceSlime | Clutch::PlaceHay => {
                let item = match clutch(fallen, height, vy, kind, kit) {
                    Clutch::PlaceCobweb => "minecraft:cobweb",
                    Clutch::PlaceSlime => "minecraft:slime_block",
                    _ => "minecraft:hay_block",
                };
                self.ai_act(
                    uuid,
                    &json!({ "do": "place_block", "pos": on_top, "item": item }),
                )
            }
            Clutch::Wait(_) | Clutch::EnderPearl | Clutch::None => return,
        };
        // What is in the cell it lands in now: the clutch's block, or not.
        let landed_in = self
            .res
            .facts()
            .get(self.world.block(on_top[0], on_top[1], on_top[2]))
            .name
            .clone();
        REFLEXES.with_borrow_mut(|m| {
            if let Some(s) = m.get_mut(&uuid) {
                s.last = Some(format!(
                    "clutch at {height:.1} over {floor}: {reply}, {on_top:?} is {landed_in}"
                ));
            }
        });
    }

    /// Runs the AI players' reflexes once: a pass of their reaction rays, the first rule that fires (or the
    /// one the model forced), done through its body.
    fn tick_ai_reflexes(&mut self) {
        use horizon_client::ai_reflex::{Act, Body, decide, forced};
        use horizon_client::ai_vision::{grid, react, sphere};
        let ids: Vec<u128> = REFLEXES.with_borrow(|m| m.keys().copied().collect());
        for uuid in ids {
            let Some(g) = self
                .lan
                .as_ref()
                .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()))
                .map(|g| {
                    (
                        g.position,
                        g.previous_position,
                        g.yaw,
                        g.pitch,
                        g.on_ground,
                        g.health,
                        g.food,
                        g.dead,
                        g.entity_id,
                        g.motion.as_ref().map_or(0, |m| m.fire_ticks),
                        g.inventory.iter().take(9).cloned().collect::<Vec<_>>(),
                    )
                })
            else {
                REFLEXES.with_borrow_mut(|m| m.remove(&uuid));
                continue;
            };
            let (
                feet,
                before,
                yaw,
                pitch,
                on_ground,
                health,
                food,
                dead,
                own_id,
                fire_ticks,
                hotbar,
            ) = g;
            let using = USING.with_borrow_mut(|u| {
                let left = u.get(&uuid).copied().unwrap_or(0).saturating_sub(1);
                if left == 0 {
                    u.remove(&uuid);
                } else {
                    u.insert(uuid, left);
                }
                left
            });
            if dead {
                continue;
            }
            let standing = PHYS.with_borrow(|m| m.get(&uuid).is_none_or(|p| p.1));
            let eye = [feet[0], feet[1] + 1.62, feet[2]];
            let velocity = [
                feet[0] - before[0],
                feet[1] - before[1],
                feet[2] - before[2],
            ];
            let seen = self.ai_seen(eye, own_id);
            let in_lava = {
                let b = self.world.block(
                    feet[0].floor() as i32,
                    feet[1].floor() as i32,
                    feet[2].floor() as i32,
                );
                self.res.facts().get(b).name.ends_with("lava")
            };
            let body = Body {
                feet,
                lo: [feet[0] - 0.3, feet[1], feet[2] - 0.3],
                hi: [feet[0] + 0.3, feet[1] + 1.8, feet[2] + 0.3],
                velocity,
                on_ground: on_ground && standing,
                health: f64::from(health),
                food: f64::from(food),
                burning: fire_ticks > 0,
                in_lava,
                // While it burns: the nearest water within 8 blocks, a level up or down from its feet.
                water: (fire_ticks > 0)
                    .then(|| {
                        let (x, y, z) = (
                            feet[0].floor() as i32,
                            feet[1].floor() as i32,
                            feet[2].floor() as i32,
                        );
                        let mut best: Option<(i32, [i32; 3])> = None;
                        for dx in -8..=8 {
                            for dz in -8..=8 {
                                for dy in -1..=1 {
                                    let d = dx * dx + dz * dz + dy * dy;
                                    if best.is_some_and(|b| b.0 <= d) {
                                        continue;
                                    }
                                    let b = self.world.block(x + dx, y + dy, z + dz);
                                    if self.res.facts().get(b).name.ends_with(":water") {
                                        best = Some((d, [x + dx, y + dy, z + dz]));
                                    }
                                }
                            }
                        }
                        best.map(|(_, c)| {
                            [
                                f64::from(c[0]) + 0.5,
                                f64::from(c[1]),
                                f64::from(c[2]) + 0.5,
                            ]
                        })
                    })
                    .flatten(),
                // Its weapon charged again (vanilla's cooldown): a hit before is weak.
                attack_ready: self.guest_attack_scale(uuid).is_none_or(|s| s >= 0.95),
            };
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
            let mut rays = grid(
                f64::from(yaw),
                f64::from(pitch),
                90.0,
                16,
                9,
                &[(REACT_RANGE, 1)],
            );
            rays.extend(sphere(64, REACT_RANGE));
            let act = REFLEXES.with_borrow_mut(|m| {
                let s = m.get_mut(&uuid)?;
                let sightings = react(eye, &rays, &seen, &solid, 1.0, &mut s.noise);
                if let Some((what, entity)) = s.forced.take() {
                    return forced(what, &body, &sightings, entity).map(|a| (None, a));
                }
                let active: Vec<_> = s
                    .rules
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !s.off.contains(i))
                    .map(|(_, r)| *r)
                    .collect();
                decide(&active, &body, &sightings).map(|(i, a)| (Some(i), a))
            });
            let Some((rule, act)) = act else { continue };
            REFLEXES.with_borrow_mut(|m| {
                if let Some(s) = m.get_mut(&uuid) {
                    s.last = Some(match rule {
                        Some(i) => format!("rule {i}: {act:?}"),
                        None => format!("forced: {act:?}"),
                    });
                }
            });
            match act {
                Act::Attack(id) => {
                    let _ = self.ai_act(uuid, &json!({ "do": "attack", "entity": id }));
                }
                Act::Jump => {
                    WANT.with_borrow_mut(|w| w.entry(uuid).or_default().1 = true);
                }
                Act::Step(dir) => {
                    // Off its walk while the reflex leads.
                    WALKS.with_borrow_mut(|w| w.remove(&uuid));
                    WANT.with_borrow_mut(|w| {
                        w.entry(uuid).or_default().0 = [dir[0] * WALK, dir[1] * WALK]
                    });
                }
                Act::Block => {
                    let _ = self.ai_act(uuid, &json!({ "do": "use_item" }));
                }
                Act::Eat | Act::Drink => {
                    if matches!(act, Act::Drink) && in_lava {
                        // Out first: toward a cell beside it that is not lava, jumping (a bank is a step up).
                        let (x, y, z) = (
                            feet[0].floor() as i32,
                            feet[1].floor() as i32,
                            feet[2].floor() as i32,
                        );
                        let mut out = None;
                        for (dx, dz) in [
                            (1, 0),
                            (-1, 0),
                            (0, 1),
                            (0, -1),
                            (1, 1),
                            (1, -1),
                            (-1, 1),
                            (-1, -1),
                        ] {
                            let lava = |y: i32| {
                                self.res
                                    .facts()
                                    .get(self.world.block(x + dx, y, z + dz))
                                    .name
                                    .ends_with("lava")
                            };
                            let free = |y: i32| {
                                !blocks(self.res.behaviours(), self.world.block(x + dx, y, z + dz))
                            };
                            if !lava(y) && !lava(y + 1) && free(y + 1) && free(y + 2) {
                                out = Some((dx, dz));
                                break;
                            }
                        }
                        if let Some((dx, dz)) = out {
                            let n = f64::from(dx * dx + dz * dz).sqrt();
                            WALKS.with_borrow_mut(|w| w.remove(&uuid));
                            WANT.with_borrow_mut(|w| {
                                *w.entry(uuid).or_default() =
                                    ([f64::from(dx) / n * WALK, f64::from(dz) / n * WALK], true)
                            });
                        }
                    }
                    if using > 0 {
                        continue;
                    }
                    // The food or the potion of its hotbar, in hand, used once: the server finishes it.
                    let drink = matches!(act, Act::Drink);
                    let pick = hotbar.iter().flatten().find(|s| {
                        let potion = s.item.ends_with("potion");
                        if drink {
                            potion
                        } else {
                            !potion
                                && !s.item.ends_with("milk_bucket")
                                && self.consumable(s).is_some()
                        }
                    });
                    let Some(stack) = pick else {
                        REFLEXES.with_borrow_mut(|m| {
                            if let Some(s) = m.get_mut(&uuid) {
                                s.last = Some(format!(
                                    "{act:?}: nothing to {} in its hotbar",
                                    if drink { "drink" } else { "eat" }
                                ));
                            }
                        });
                        continue;
                    };
                    let item = stack.item.to_string();
                    let reply = self.ai_act(uuid, &json!({ "do": "use_item", "item": item }));
                    if reply.get("error").is_none() {
                        USING.with_borrow_mut(|u| u.insert(uuid, 34));
                    }
                }
                Act::Wait => {}
            }
        }
    }

    /// `plan_build` without Agent Control (the phones' build): no build planner there.
    #[cfg(not(feature = "agent-control"))]
    fn ai_plan_build(&mut self, _uuid: u128, _input: &Value) -> Value {
        json!({ "error": "this build has no build planner" })
    }

    /// `plan_build`: lays a build out in layers for its hands and says what it takes.
    #[cfg(feature = "agent-control")]
    fn ai_plan_build(&mut self, uuid: u128, input: &Value) -> Value {
        use horizon_client::builder::layers::{Direction, layered};
        let direction = match input["direction"].as_str().map(Direction::parse) {
            None => Direction::Up,
            Some(Some(d)) => d,
            Some(None) => {
                return json!({ "error": "direction is up, down, north, south, east or west" });
            }
        };
        let request: horizon_client::builder::BuildRequest =
            match serde_json::from_value(input["build"].clone()) {
                Ok(r) => r,
                Err(e) => return json!({ "error": format!("the build: {e}") }),
            };
        let mut heights = HashMap::new();
        if let Ok(((x0, z0), (x1, z1))) = super::build::chunk_area(&request) {
            for x in x0 * 16..x1 * 16 + 16 {
                for z in z0 * 16..z1 * 16 + 16 {
                    if let Some(y) = self.surface_y_at(x, z) {
                        heights.insert((x, z), y);
                    }
                }
            }
        }
        // A hand build is small: a player's, not the server's.
        let planned = match crate::game::builder_control::plan_server_build(
            &request,
            &|x, z| heights.get(&(x, z)).copied(),
            HAND_BUILD_BLOCKS,
        ) {
            Ok(p) => p.planned_blocks(),
            Err(e) => return json!({ "error": e }),
        };
        let behaviours = self.res.behaviours();
        let world = &self.world;
        let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
        let built = match layered(&planned, direction, &solid) {
            Ok(b) => b,
            Err(e) => return json!({ "error": e }),
        };
        let layers: Vec<Value> = built
            .layers
            .iter()
            .map(|l| json!({ "blocks": l.blocks.len(), "materials": l.materials }))
            .collect();
        let answer = json!({ "ok": true, "blocks": planned.len(), "materials": built.materials, "layers": layers });
        BUILDS.with_borrow_mut(|b| {
            b.insert(
                uuid,
                Building {
                    layers: built.layers,
                    layer: 0,
                    next: 0,
                    placing: false,
                    wait: 0,
                    stuck: None,
                    pillared: 0,
                    by_script: 0,
                    walked: false,
                    pillar: None,
                    fails: 0,
                    clearing: None,
                    cleared: 0,
                    last: None,
                },
            )
        });
        answer
    }

    /// Its hands place the next block of its build, when its time comes.
    fn tick_ai_build(&mut self, uuid: u128) {
        let Some((block_pos, block)) = BUILDS.with_borrow_mut(|b| {
            let b = b.get_mut(&uuid)?;
            if !b.placing {
                return None;
            }
            if b.wait > 0 {
                b.wait -= 1;
                return None;
            }
            while b.layer < b.layers.len() && b.next >= b.layers[b.layer].blocks.len() {
                b.layer += 1;
                b.next = 0;
            }
            let Some(layer) = b.layers.get(b.layer) else {
                b.placing = false;
                return None;
            };
            Some(layer.blocks[b.next].clone())
        }) else {
            return;
        };
        let Some(feet) = self
            .lan
            .as_ref()
            .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid))
            .map(|g| g.position)
        else {
            return;
        };
        let c = [
            f64::from(block_pos[0]) + 0.5,
            f64::from(block_pos[1]) + 0.5,
            f64::from(block_pos[2]) + 0.5,
        ];
        let eye = [feet[0], feet[1] + 1.62, feet[2]];
        let far =
            ((c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2)).sqrt();
        let stuck = |why: String| {
            BUILDS.with_borrow_mut(|b| {
                if let Some(b) = b.get_mut(&uuid) {
                    b.placing = false;
                    b.stuck = Some(why);
                }
            })
        };
        // Its own body in the cell: vanilla places nothing there.
        let in_body = feet[0] + 0.3 > f64::from(block_pos[0])
            && feet[0] - 0.3 < f64::from(block_pos[0] + 1)
            && feet[2] + 0.3 > f64::from(block_pos[2])
            && feet[2] - 0.3 < f64::from(block_pos[2] + 1)
            && feet[1] + 1.8 > f64::from(block_pos[1])
            && feet[1] < f64::from(block_pos[1] + 1);
        // A face it sees to place it against, as a player's click needs.
        let seen = {
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
            super::ai_path::visible_support(block_pos, eye, &solid).is_some()
        };
        if far > PLACE_REACH || in_body || !seen {
            // Walk to a spot it reaches it from, off the build still to come, once, unless it walks already.
            if WALKS.with_borrow(|w| w.contains_key(&uuid)) {
                return;
            }
            let flat = ((c[0] - feet[0]).powi(2) + (c[2] - feet[2]).powi(2)).sqrt();
            let walked = BUILDS.with_borrow_mut(|b| {
                b.get_mut(&uuid)
                    .map(|b| std::mem::replace(&mut b.walked, true))
            });
            if walked == Some(false) {
                let to_come: std::collections::HashSet<[i32; 3]> = BUILDS.with_borrow(|b| {
                    b.get(&uuid).map_or_else(Default::default, |b| {
                        b.layers
                            .iter()
                            .enumerate()
                            .skip(b.layer)
                            .flat_map(|(i, l)| {
                                l.blocks.iter().skip(if i == b.layer { b.next } else { 0 })
                            })
                            .map(|(p, _)| *p)
                            .collect()
                    })
                });
                let behaviours = self.res.behaviours();
                let world = &self.world;
                let solid = |x: i32, y: i32, z: i32| blocks(behaviours, world.block(x, y, z));
                if let Some(spot) = super::ai_path::build_spot(
                    block_pos,
                    feet,
                    PLACE_REACH,
                    &|p| to_come.contains(&p),
                    &solid,
                ) {
                    WALKS.with_borrow_mut(|w| {
                        w.insert(
                            uuid,
                            [
                                f64::from(spot[0]) + 0.5,
                                f64::from(spot[1]),
                                f64::from(spot[2]) + 0.5,
                            ],
                        )
                    });
                    return;
                }
                // Too high to reach from any ground: to the ground beside under it, to pillar up from there.
                if c[1] > eye[1] && flat > 2.5 {
                    let low = [block_pos[0], feet[1].floor() as i32 + 1, block_pos[2]];
                    if let Some(spot) = super::ai_path::build_spot(
                        low,
                        feet,
                        2.5,
                        &|p| to_come.contains(&p),
                        &solid,
                    ) {
                        BUILDS.with_borrow_mut(|b| {
                            if let Some(b) = b.get_mut(&uuid) {
                                b.walked = false;
                                b.last = Some(format!(
                                    "{block_pos:?} is high: going under it to pillar up"
                                ));
                            }
                        });
                        WALKS.with_borrow_mut(|w| {
                            w.insert(
                                uuid,
                                [
                                    f64::from(spot[0]) + 0.5,
                                    f64::from(spot[1]),
                                    f64::from(spot[2]) + 0.5,
                                ],
                            )
                        });
                        return;
                    }
                }
            }
            // Never set into its own body.
            if in_body {
                stuck(format!(
                    "{block_pos:?}: you stand in it, and there's no spot near to place it from"
                ));
                return;
            }
            // Up to it: a pillar under its feet, if it has what to stand on.
            if c[1] > eye[1] && flat <= 3.0 {
                let hotbar: Vec<String> = self
                    .lan
                    .as_ref()
                    .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid))
                    .map(|g| {
                        g.inventory
                            .iter()
                            .take(9)
                            .flatten()
                            .map(|s| s.item.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let support = [
                    "minecraft:scaffolding",
                    "minecraft:dirt",
                    "minecraft:cobblestone",
                ]
                .into_iter()
                .find(|s| hotbar.iter().any(|h| h == s));
                if let Some(support) = support {
                    let under = [
                        feet[0].floor() as i32,
                        feet[1].floor() as i32,
                        feet[2].floor() as i32,
                    ];
                    // The jump, then the block where its feet were, once it is a block up.
                    let base = BUILDS.with_borrow_mut(|b| {
                        let p = &mut b.get_mut(&uuid)?.pillar;
                        if let Some((_, ticks)) = p {
                            *ticks += 1;
                        }
                        *p
                    });
                    let Some((base, ticks)) = base else {
                        BUILDS.with_borrow_mut(|b| {
                            b.get_mut(&uuid).map(|b| b.pillar = Some((under, 0)))
                        });
                        WANT.with_borrow_mut(|w| w.entry(uuid).or_default().1 = true);
                        return;
                    };
                    // A jump that never takes it a block up (a ceiling over it): no pillar here.
                    let up = feet[1] >= f64::from(base[1]) + 1.0;
                    if !up && ticks < PILLAR_JUMP {
                        return;
                    }
                    BUILDS.with_borrow_mut(|b| b.get_mut(&uuid).map(|b| b.pillar = None));
                    let under = base;
                    let reply = if up {
                        self.ai_act(
                            uuid,
                            &json!({ "do": "place_block", "pos": under, "item": support }),
                        )
                    } else {
                        json!({ "error": "no room to jump" })
                    };
                    BUILDS.with_borrow_mut(|b| {
                        if let Some(b) = b.get_mut(&uuid) {
                            b.last = Some(format!("pillar at {under:?}: {reply}"));
                        }
                    });
                    if reply.get("error").is_none() {
                        BUILDS.with_borrow_mut(|b| {
                            if let Some(b) = b.get_mut(&uuid) {
                                b.pillared += 1;
                                b.wait = PLACE_EVERY;
                            }
                        });
                        return;
                    }
                }
            }
            // No way for its hands: a script sets it.
            BUILDS.with_borrow_mut(|b| {
                if let Some(b) = b.get_mut(&uuid)
                    && !b.last.as_deref().is_some_and(|l| l.starts_with("pillar"))
                {
                    b.last = Some(format!(
                        "{block_pos:?}: out of reach ({far:.1}) from {feet:?}"
                    ));
                }
            });
            let set = self.set_block_by_script(block_pos, &block);
            BUILDS.with_borrow_mut(|b| {
                if let Some(b) = b.get_mut(&uuid) {
                    match set {
                        Ok(()) => {
                            b.by_script += 1;
                            b.next += 1;
                            b.walked = false;
                            b.wait = PLACE_EVERY;
                        }
                        Err(e) => {
                            b.placing = false;
                            b.stuck = Some(format!("{block} at {block_pos:?}: {e}"));
                        }
                    }
                }
            });
            return;
        }
        let already = self.world.block(block_pos[0], block_pos[1], block_pos[2]);
        let item = block.split('[').next().unwrap_or(&block).to_owned();
        let item = if item.contains(':') {
            item
        } else {
            format!("minecraft:{item}")
        };
        // What fills the cell (leaves, a log, stone) is broken first, as long as breaking takes, as a player
        // clears the way: a hand places only into air, a fluid or what is replaceable (grass, snow).
        let in_way = {
            let behaviours = self.res.behaviours();
            *self.res.facts().get(already).name != *item
                && !behaviours.is_air(already)
                && !behaviours.is_replaceable(already)
        };
        if in_way {
            let facts = self.res.facts().get(already);
            let (hardness, what) = (facts.hardness, facts.name.clone());
            if hardness < 0.0 {
                stuck(format!("{what} at {block_pos:?} cannot be broken"));
                return;
            }
            let due = BUILDS.with_borrow(|b| {
                b.get(&uuid)
                    .and_then(|b| b.clearing)
                    .filter(|c| c.0 == block_pos)
                    .map(|c| c.1)
            });
            // By hand: what a hand harvests (wood, leaves, dirt) at its pace, the rest at a hand's slow one.
            let left =
                due.unwrap_or_else(|| super::ai_mine::dig_ticks(hardness, 1.0, hardness <= 2.0));
            if left > 0 {
                BUILDS.with_borrow_mut(|b| {
                    if let Some(b) = b.get_mut(&uuid) {
                        b.clearing = Some((block_pos, left - 1));
                        b.last = Some(format!(
                            "breaking {what} at {block_pos:?} out of the way, {left} ticks"
                        ));
                    }
                });
                return;
            }
            let reply = self.ai_act(uuid, &json!({ "do": "break_block", "pos": block_pos }));
            let gone = self.world.block(block_pos[0], block_pos[1], block_pos[2]) != already;
            BUILDS.with_borrow_mut(|b| {
                if let Some(b) = b.get_mut(&uuid) {
                    b.clearing = None;
                    if gone {
                        b.cleared += 1;
                    } else {
                        b.fails += 1;
                    }
                    b.last = Some(format!(
                        "broke {what} at {block_pos:?} out of the way: {reply}"
                    ));
                }
            });
            if gone {
                return;
            }
        }
        let reply = if *self.res.facts().get(already).name == *item {
            json!({ "ok": true })
        } else {
            self.ai_act(
                uuid,
                &json!({ "do": "place_block", "pos": block_pos, "item": item }),
            )
        };
        if let Some(e) = reply.get("error").and_then(Value::as_str) {
            stuck(format!("{block} at {block_pos:?}: {e}"));
            return;
        }
        // The world says whether it took: a use that passed (its own body or a mob in the cell) is tried again
        // a few times, then the block is set by script.
        let now = self.world.block(block_pos[0], block_pos[1], block_pos[2]);
        let placed = *self.res.facts().get(now).name == *item;
        let fails = BUILDS.with_borrow_mut(|b| {
            b.get_mut(&uuid).map_or(0, |b| {
                if placed {
                    b.fails = 0;
                } else {
                    b.fails += 1;
                }
                b.fails
            })
        });
        BUILDS.with_borrow_mut(|b| {
            if let Some(b) = b.get_mut(&uuid) {
                b.last = Some(format!(
                    "{block_pos:?}: {reply}{}",
                    if placed {
                        String::new()
                    } else {
                        format!(", not placed ({})", LAST_PLACE.with_borrow(String::clone))
                    }
                ));
            }
        });
        let by_script =
            !placed && fails >= PLACE_TRIES && self.set_block_by_script(block_pos, &block).is_ok();
        BUILDS.with_borrow_mut(|b| {
            if let Some(b) = b.get_mut(&uuid) {
                b.wait = PLACE_EVERY;
                if placed || by_script {
                    b.next += 1;
                    b.walked = false;
                    b.fails = 0;
                    b.by_script += usize::from(by_script);
                } else if fails >= PLACE_TRIES {
                    b.placing = false;
                    b.stuck = Some(format!("{block} at {block_pos:?}: the world won't take it"));
                }
            }
        });
    }

    /// `ai-act`: one thing the AI player's body does.
    pub(super) fn ai_act(&mut self, uuid: u128, input: &Value) -> Value {
        let Some((entity_id, eye, yaw, pitch, items)) = self.lan.as_ref().and_then(|h| {
            h.hub
                .guests
                .iter()
                .find(|g| g.uuid == uuid && g.is_ai())
                .map(|g| {
                    let items: Vec<Option<String>> = g
                        .inventory
                        .iter()
                        .take(9)
                        .map(|s| s.as_ref().map(|s| s.item.to_string()))
                        .collect();
                    (
                        g.entity_id,
                        [g.position[0], g.position[1] + 1.62, g.position[2]],
                        g.yaw,
                        g.pitch,
                        items,
                    )
                })
        }) else {
            return json!({ "error": "no AI player of that uuid here" });
        };
        let pos = || -> Option<[i32; 3]> {
            let p = input["pos"].as_array()?;
            let n: Vec<i32> = p
                .iter()
                .filter_map(|v| v.as_i64().and_then(|v| i32::try_from(v).ok()))
                .collect();
            <[i32; 3]>::try_from(n).ok()
        };
        let center = |p: [i32; 3]| {
            [
                f64::from(p[0]) + 0.5,
                f64::from(p[1]) + 0.5,
                f64::from(p[2]) + 0.5,
            ]
        };
        let face_toward = |p: [i32; 3]| -> [i32; 3] {
            // The face of block p that faces the eye: the axis it is farthest along.
            let c = center(p);
            let d = [eye[0] - c[0], eye[1] - c[1], eye[2] - c[2]];
            let k = (0..3)
                .max_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs()))
                .unwrap_or(1);
            let mut f = [0; 3];
            f[k] = if d[k] >= 0.0 { 1 } else { -1 };
            f
        };
        let turn = |game: &mut Self, at: [f64; 3]| {
            let rot = look(eye, at);
            if let Some(host) = game.lan.as_mut()
                && let Some(i) = host.hub.guests.iter().position(|g| g.uuid == uuid)
            {
                host.hub.guests.update(i, |g| {
                    (g.yaw, g.pitch) = rot;
                    g.head_yaw = rot.0;
                });
            }
        };
        let Some(epoch) = self.native_lifecycle.epoch() else {
            return json!({ "error": "the world isn't open" });
        };
        let player = mod_api::__private::game::player_ref(
            mod_api::EntityRef::new(epoch, entity_id as u32),
            uuid,
        );
        let action = match input["do"].as_str().unwrap_or_default() {
            "go_to" => {
                let Some(p) = pos() else {
                    return json!({ "error": "pos is [x, y, z]" });
                };
                WALKS.with_borrow_mut(|w| {
                    w.insert(
                        uuid,
                        [
                            f64::from(p[0]) + 0.5,
                            f64::from(p[1]),
                            f64::from(p[2]) + 0.5,
                        ],
                    )
                });
                return json!({ "ok": true, "walking": true });
            }
            "stop" => {
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
                super::ai_mine::MINES.with_borrow_mut(|m| m.remove(&uuid));
                BUILDS.with_borrow_mut(|b| {
                    if let Some(b) = b.get_mut(&uuid) {
                        b.placing = false;
                    }
                });
                return json!({ "ok": true });
            }
            "plan_build" => return self.ai_plan_build(uuid, input),
            "mine" => {
                let feet = [eye[0], eye[1] - 1.62, eye[2]];
                return self.ai_mine(uuid, feet, input);
            }
            "craft" => {
                let Some(item) = input["item"].as_str() else {
                    return json!({ "error": "craft which item?" });
                };
                let count = input["count"].as_u64().unwrap_or(1).min(64) as u32;
                let table = pos();
                return match self.ai_craft(uuid, item, count, table) {
                    Ok(made) => json!({ "ok": true, "made": made }),
                    Err(e) => json!({ "error": e }),
                };
            }
            "set_reflexes" => {
                let rules = match input["preset"].as_str() {
                    Some(name) => match horizon_client::ai_reflex_presets::preset(name) {
                        Some(rules) => rules,
                        None => {
                            return json!({ "error": format!("no preset {name:?}: {}", horizon_client::ai_reflex_presets::described()) });
                        }
                    },
                    None => input["rules"].clone(),
                };
                let rules = match horizon_client::ai_reflex::parse_rules(&rules) {
                    Ok(r) => r,
                    Err(e) => return json!({ "error": e }),
                };
                let n = rules.len();
                REFLEXES.with_borrow_mut(|m| {
                    m.insert(
                        uuid,
                        Reflexes {
                            rules,
                            off: Default::default(),
                            forced: None,
                            noise: horizon_client::ai_vision::Noise::new(
                                uuid as u64 ^ (uuid >> 64) as u64,
                            ),
                            last: None,
                        },
                    )
                });
                return json!({ "ok": true, "rules": n });
            }
            "use_reflex" => {
                return REFLEXES.with_borrow_mut(|m| {
                    let state = m.entry(uuid).or_insert_with(|| Reflexes {
                        rules: Vec::new(),
                        off: Default::default(),
                        forced: None,
                        noise: horizon_client::ai_vision::Noise::new(uuid as u64 ^ (uuid >> 64) as u64),
                        last: None,
                    });
                    if let Some(rule) = input["rule"].as_u64() {
                        let rule = rule as usize;
                        if rule >= state.rules.len() {
                            return json!({ "error": format!("you have {} rules", state.rules.len()) });
                        }
                        if input["enabled"].as_bool().unwrap_or(true) {
                            state.off.remove(&rule);
                        } else {
                            state.off.insert(rule);
                        }
                        return json!({ "ok": true });
                    }
                    let act = match horizon_client::ai_reflex::parse_rules(
                        &json!([{ "when": "burning", "do": input["reflex"] }]),
                    ) {
                        Ok(r) => r[0].act,
                        Err(e) => return json!({ "error": e }),
                    };
                    let entity = input["entity"].as_i64().and_then(|i| i32::try_from(i).ok());
                    state.forced = Some((act, entity));
                    json!({ "ok": true })
                });
            }
            "build" => {
                return BUILDS.with_borrow_mut(|b| match b.get_mut(&uuid) {
                    Some(b) => {
                        b.placing = true;
                        b.stuck = None;
                        json!({ "ok": true, "layer": b.layer, "layers": b.layers.len() })
                    }
                    None => json!({ "error": "plan a build first (plan_build)" }),
                });
            }
            "look_at" => {
                let Some(p) = pos() else {
                    return json!({ "error": "pos is [x, y, z]" });
                };
                turn(self, center(p));
                return json!({ "ok": true });
            }
            "break_block" => {
                let Some(p) = pos() else {
                    return json!({ "error": "pos is [x, y, z]" });
                };
                turn(self, center(p));
                mod_api::PlayerAction::BreakBlock { pos: p }
            }
            "place_block" => {
                let Some(p) = pos() else {
                    return json!({ "error": "pos is [x, y, z]" });
                };
                let item = input["item"].as_str().unwrap_or_default();
                let wanted = if item.contains(':') {
                    item.to_owned()
                } else {
                    format!("minecraft:{item}")
                };
                let Some(slot) = items
                    .iter()
                    .position(|s| s.as_deref() == Some(wanted.as_str()))
                else {
                    return json!({ "error": format!("no {wanted} in your hotbar") });
                };
                if let Some(host) = self.lan.as_mut()
                    && let Some(i) = host.hub.guests.iter().position(|g| g.uuid == uuid)
                {
                    host.hub.guests.update(i, |g| g.selected = slot);
                }
                // Placed as a player clicks: on the face toward p of a solid neighbour whose face the eye sees
                // (a face turned away is one the server's reach check refuses: "Passed", nothing placed); with
                // none, the one behind p first, then any (none: against the one behind all the same).
                let behaviours = self.res.behaviours();
                let f = {
                    let solid =
                        |x: i32, y: i32, z: i32| blocks(behaviours, self.world.block(x, y, z));
                    let toward = face_toward(p);
                    let behind = [-toward[0], -toward[1], -toward[2]];
                    super::ai_path::visible_support(p, eye, &solid)
                        .or_else(|| {
                            [
                                behind,
                                [0, -1, 0],
                                [0, 1, 0],
                                [1, 0, 0],
                                [-1, 0, 0],
                                [0, 0, 1],
                                [0, 0, -1],
                            ]
                            .into_iter()
                            .find(|d| solid(p[0] + d[0], p[1] + d[1], p[2] + d[2]))
                        })
                        .unwrap_or(behind)
                };
                let against = [p[0] + f[0], p[1] + f[1], p[2] + f[2]];
                let back = [-f[0], -f[1], -f[2]];
                let against_name = self
                    .res
                    .facts()
                    .get(self.world.block(against[0], against[1], against[2]))
                    .name
                    .clone();
                LAST_PLACE.with_borrow_mut(|l| {
                    *l = format!(
                        "against {against:?} {against_name} face {back:?} eye [{:.2}, {:.2}, {:.2}] slot {slot}",
                        eye[0], eye[1], eye[2]
                    );
                });
                let c = center(against);
                let point = [
                    c[0] + f64::from(back[0]) * 0.5,
                    c[1] + f64::from(back[1]) * 0.5,
                    c[2] + f64::from(back[2]) * 0.5,
                ];
                turn(self, point);
                mod_api::PlayerAction::UseOn {
                    hand: mod_api::Hand::Main,
                    pos: against,
                    hit: mod_api::BlockHit::new(point, back, false),
                }
            }
            "attack" => {
                let Some(id) = input["entity"].as_i64().and_then(|i| u32::try_from(i).ok()) else {
                    return json!({ "error": "attack which entity?" });
                };
                mod_api::PlayerAction::Attack {
                    target: mod_api::EntityRef::new(epoch, id),
                }
            }
            "use_item" => {
                // With an item of its hotbar in hand, and looking at a point, if it says so.
                if let Some(wanted) = input["item"].as_str() {
                    let wanted = if wanted.contains(':') {
                        wanted.to_owned()
                    } else {
                        format!("minecraft:{wanted}")
                    };
                    let Some(slot) = items
                        .iter()
                        .position(|s| s.as_deref() == Some(wanted.as_str()))
                    else {
                        return json!({ "error": format!("no {wanted} in your hotbar") });
                    };
                    if let Some(host) = self.lan.as_mut()
                        && let Some(i) = host.hub.guests.iter().position(|g| g.uuid == uuid)
                    {
                        host.hub.guests.update(i, |g| g.selected = slot);
                    }
                }
                if let Some(at) = input["at"].as_array() {
                    let at: Vec<f64> = at.iter().filter_map(Value::as_f64).collect();
                    if let Ok(at) = <[f64; 3]>::try_from(at) {
                        turn(self, at);
                    }
                }
                mod_api::PlayerAction::UseItem {
                    hand: mod_api::Hand::Main,
                }
            }
            other => return json!({ "error": format!("the body can't {other:?}") }),
        };
        let _ = (yaw, pitch);
        match self.player_perform_action(player, action) {
            Ok(outcome) => json!({ "ok": true, "outcome": format!("{outcome:?}") }),
            Err(refused) => json!({ "error": format!("refused: {refused:?}") }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs its body `ticks` ticks walking east, from standing at `at`.
    fn walk(
        at: [f64; 3],
        ticks: usize,
        solid: &dyn Fn(i32, i32, i32) -> bool,
    ) -> Vec<([f64; 3], bool)> {
        let (mut p, mut vy, mut ground) = (at, 0.0, true);
        let mut out = Vec::new();
        for _ in 0..ticks {
            (p, vy, ground) = physics(p, vy, ground, [WALK, 0.0], false, solid);
            out.push((p, ground));
        }
        out
    }

    #[test]
    fn it_walks_jumps_a_step_and_stops_at_a_wall() {
        // Ground at y 63 (feet at 64), a step at x 3, a wall from x 6.
        let solid = |x: i32, y: i32, _z: i32| y <= 63 || (x >= 3 && y <= 64) || (x >= 6 && y <= 70);
        let path = walk([0.5, 64.0, 0.5], 80, &solid);
        // Never more than a jump's climb in a tick, never inside a block.
        for w in path.windows(2) {
            assert!(w[1].0[1] - w[0].0[1] <= JUMP + 1e-9, "{w:?}");
        }
        let top = path.iter().map(|(p, _)| p[1]).fold(f64::MIN, f64::max);
        assert!(top > 65.0 && top < 65.3, "a jump of about 1.25: {top}");
        let (end, standing) = *path.last().unwrap();
        assert!(standing && end[1] == 65.0, "on the step: {end:?}");
        assert!(
            end[0] > 5.0 && end[0] <= 5.7,
            "stopped by the wall: {end:?}"
        );
    }

    #[test]
    fn it_falls_with_gravity_and_wont_walk_off_a_cliff() {
        // Standing in the air: it falls, about 0.08 more each tick, and lands on y 60.
        let ground = |_x: i32, y: i32, _z: i32| y <= 59;
        let (mut p, mut vy, mut on) = ([0.5, 70.0, 0.5], 0.0, true);
        let mut ys = Vec::new();
        for _ in 0..40 {
            (p, vy, on) = physics(p, vy, on, [0.0, 0.0], false, &ground);
            ys.push(p[1]);
        }
        assert!(ys[0] == 70.0 && ys[2] < ys[1] && ys[1] <= ys[0], "{ys:?}");
        assert!(on && p[1] == 60.0, "landed: {p:?}");
        // At a drop of 5 it stops at the edge; at a drop of 2 it walks on down.
        let cliff = |depth: i32| {
            move |x: i32, y: i32, _z: i32| if x >= 2 { y <= 63 - depth } else { y <= 63 }
        };
        let (edge, _) = *walk([0.5, 64.0, 0.5], 40, &cliff(5)).last().unwrap();
        assert!(
            edge[0] < 2.4 && edge[1] == 64.0,
            "at the edge, as a player stands: {edge:?}"
        );
        let (down, standing) = *walk([0.5, 64.0, 0.5], 40, &cliff(2)).last().unwrap();
        assert!(down[0] > 4.0 && down[1] == 62.0 && standing, "{down:?}");
    }

    #[test]
    fn a_cobweb_holds_it() {
        let ground = |_x: i32, y: i32, _z: i32| y <= 63;
        // A quarter of a walk across; falling in it, a twentieth of its speed down.
        let (p, _, _) = physics_in(
            [0.5, 64.0, 0.5],
            0.0,
            true,
            [WALK, 0.0],
            false,
            true,
            &ground,
        );
        assert!((p[0] - 0.5 - WALK * 0.25).abs() < 1e-9, "{p:?}");
        let (p, _, on) = physics_in(
            [0.5, 70.0, 0.5],
            -3.0,
            false,
            [0.0, 0.0],
            false,
            true,
            &ground,
        );
        assert!(
            !on && (70.0 - p[1] - 3.0 * f64::from(0.05_f32)).abs() < 1e-6,
            "{p:?}"
        );
    }

    #[test]
    fn a_jump_rises_and_lands_where_it_began() {
        let ground = |_x: i32, y: i32, _z: i32| y <= 63;
        let (mut p, mut vy, mut on) =
            physics([0.5, 64.0, 0.5], 0.0, true, [0.0, 0.0], true, &ground);
        assert!(!on && p[1] > 64.4, "up {p:?}");
        let mut ticks = 1;
        while !on {
            (p, vy, on) = physics(p, vy, on, [0.0, 0.0], false, &ground);
            ticks += 1;
        }
        assert_eq!(p[1], 64.0);
        assert!(
            (11..=13).contains(&ticks),
            "a jump takes about 12 ticks: {ticks}"
        );
    }

    #[test]
    fn it_looks_where_vanilla_says() {
        let (yaw, pitch) = look([0.0, 0.0, 0.0], [0.0, 0.0, 5.0]);
        assert!(yaw.abs() < 1e-4 && pitch.abs() < 1e-4, "south is yaw 0");
        let (yaw, _) = look([0.0, 0.0, 0.0], [-5.0, 0.0, 0.0]);
        assert!((yaw - 90.0).abs() < 1e-4, "west is 90");
        let (_, pitch) = look([0.0, 0.0, 0.0], [0.0, -5.0, 0.0001]);
        assert!((pitch - 90.0).abs() < 1e-2, "down is 90");
    }

    #[test]
    fn uuids_and_properties_are_read_as_the_server_writes_them() {
        assert_eq!(
            parse_uuid("069a79f4-44e9-4726-a5be-fca90e38aaf5"),
            Some(0x069a79f444e94726a5befca90e38aaf5)
        );
        assert_eq!(
            parse_uuid("069a79f444e94726a5befca90e38aaf5"),
            Some(0x069a79f444e94726a5befca90e38aaf5)
        );
        assert_eq!(parse_uuid("nope"), None);
        let p = parse_properties(
            &json!([{ "name": "textures", "value": "e30=", "signature": "c2ln" }]),
        )
        .unwrap();
        assert_eq!(
            (p[0].name.as_str(), p[0].signature.as_deref()),
            ("textures", Some("c2ln"))
        );
        assert!(parse_properties(&json!([{ "value": "x" }])).is_err());
        assert!(parse_properties(&json!(vec![json!({ "name": "a", "value": "b" }); 17])).is_err());
    }
}
