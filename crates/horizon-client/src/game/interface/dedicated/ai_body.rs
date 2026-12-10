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
use super::Game;
use horizon_protocol::packets::login::Property;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

/// A player's walking speed, blocks a tick (`Player` walking at 0.1 with its attribute's 4.317 blocks/s).
const WALK: f64 = 4.317 / 20.0;
/// The most blocks one hand build may have.
const HAND_BUILD_BLOCKS: usize = 4096;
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
}

thread_local! {
    static BUILDS: RefCell<HashMap<u128, Building>> = RefCell::new(HashMap::new());
    /// Where each AI player walks to (by uuid).
    static WALKS: RefCell<HashMap<u128, [f64; 3]>> = RefCell::new(HashMap::new());
}

/// The yaw and pitch from `eye` to `at`, vanilla's degrees (yaw 0 is +Z, 90 is -X).
pub(super) fn look(eye: [f64; 3], at: [f64; 3]) -> (f32, f32) {
    let d = [at[0] - eye[0], at[1] - eye[1], at[2] - eye[2]];
    let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
    let yaw = (-d[0].atan2(d[2])).to_degrees() as f32;
    let pitch = (-d[1].atan2(flat)).to_degrees() as f32;
    (yaw, pitch)
}

/// The next step from `from` toward `to` on ground `solid(x, y, z)` reads: where its feet go and whether it
/// stands, or None when it can't go on (a wall over one block, a drop over `DROP`, or arrived).
pub(super) fn step(
    from: [f64; 3],
    to: [f64; 3],
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Option<[f64; 3]> {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    let flat = (dx * dx + dz * dz).sqrt();
    if flat < 0.3 {
        return None;
    }
    let k = WALK.min(flat) / flat;
    let (nx, nz) = (from[0] + dx * k, from[2] + dz * k);
    let (bx, bz) = (nx.floor() as i32, nz.floor() as i32);
    let feet = from[1].floor() as i32;
    let free = |y: i32| !solid(bx, y, bz) && !solid(bx, y + 1, bz);
    // Level, one up (a jump), or down to the ground below.
    let y = if free(feet) {
        let mut y = feet;
        while y > feet - DROP && !solid(bx, y - 1, bz) {
            y -= 1;
        }
        if !solid(bx, y - 1, bz) {
            return None;
        }
        y
    } else if free(feet + 1) && !solid(bx, feet + 2, bz) {
        feet + 1
    } else {
        return None;
    };
    Some([nx, f64::from(y), nz])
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
            "ai-status" => match hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()) {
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
                    "build": BUILDS.with_borrow(|b| b.get(&uuid).map(|b| json!({
                        "placing": b.placing,
                        "layer": b.layer,
                        "layers": b.layers.len(),
                        "placed_in_layer": b.next,
                        "layer_materials": b.layers.get(b.layer).map(|l| &l.materials),
                        "stuck": b.stuck,
                        "pillared": b.pillared,
                        "set_by_script": b.by_script,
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
            let Some((from, dead)) = self
                .lan
                .as_ref()
                .and_then(|h| h.hub.guests.iter().find(|g| g.uuid == uuid && g.is_ai()))
                .map(|g| (g.position, g.dead))
            else {
                WALKS.with_borrow_mut(|w| w.remove(&uuid));
                continue;
            };
            let behaviours = self.res.behaviours();
            let world = &self.world;
            let solid = |x: i32, y: i32, z: i32| behaviours.is_solid(world.block(x, y, z));
            match (!dead).then(|| step(from, target, &solid)).flatten() {
                Some(next) => {
                    let eye = [from[0], from[1] + 1.62, from[2]];
                    let (yaw, _) = look(eye, [target[0], eye[1], target[2]]);
                    if let Some(host) = self.lan.as_mut() {
                        host.hub.ai_move(uuid, next, (yaw, 0.0), true);
                    }
                }
                None => {
                    WALKS.with_borrow_mut(|w| w.remove(&uuid));
                }
            }
        }
    }

    /// `plan_build`: lays a build out in layers for its hands and says what it takes.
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
        let solid = |x: i32, y: i32, z: i32| behaviours.is_solid(world.block(x, y, z));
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
        if far > PLACE_REACH {
            // Walk beside it first, once, unless it walks already.
            if WALKS.with_borrow(|w| w.contains_key(&uuid)) {
                return;
            }
            let flat = ((c[0] - feet[0]).powi(2) + (c[2] - feet[2]).powi(2)).sqrt();
            let walked = BUILDS.with_borrow_mut(|b| {
                b.get_mut(&uuid)
                    .map(|b| std::mem::replace(&mut b.walked, true))
            });
            if flat > 2.5 && walked == Some(false) {
                let near = [c[0] + 2.0, c[2]];
                let ground = self
                    .surface_y_at(near[0].floor() as i32, near[1].floor() as i32)
                    .map_or(feet[1], |y| f64::from(y + 1));
                WALKS.with_borrow_mut(|w| w.insert(uuid, [near[0], ground, near[1]]));
                return;
            }
            // Up to it: a pillar under its feet, if it has what to stand on.
            if c[1] > eye[1] && flat <= 2.5 {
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
                    // The jump, then the block where its feet were.
                    if let Some(host) = self.lan.as_mut() {
                        host.hub.ai_move(
                            uuid,
                            [feet[0], feet[1] + 1.0, feet[2]],
                            (0.0, 90.0),
                            false,
                        );
                    }
                    let reply = self.ai_act(
                        uuid,
                        &json!({ "do": "place_block", "pos": under, "item": support }),
                    );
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
        let reply = if *self.res.facts().get(already).name == *item {
            json!({ "ok": true })
        } else {
            self.ai_act(
                uuid,
                &json!({ "do": "place_block", "pos": block_pos, "item": item }),
            )
        };
        match reply.get("error").and_then(Value::as_str) {
            Some(e) => stuck(format!("{block} at {block_pos:?}: {e}")),
            None => BUILDS.with_borrow_mut(|b| {
                if let Some(b) = b.get_mut(&uuid) {
                    b.next += 1;
                    b.walked = false;
                    b.wait = PLACE_EVERY;
                }
            }),
        }
    }

    /// `ai-act`: one thing the AI player's body does.
    fn ai_act(&mut self, uuid: u128, input: &Value) -> Value {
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
                BUILDS.with_borrow_mut(|b| {
                    if let Some(b) = b.get_mut(&uuid) {
                        b.placing = false;
                    }
                });
                return json!({ "ok": true });
            }
            "plan_build" => return self.ai_plan_build(uuid, input),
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
                // Placed against the neighbour on the side toward the eye, on its face toward p.
                let f = face_toward(p);
                let against = [p[0] + f[0], p[1] + f[1], p[2] + f[2]];
                let back = [-f[0], -f[1], -f[2]];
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
            "use_item" => mod_api::PlayerAction::UseItem {
                hand: mod_api::Hand::Main,
            },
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

    #[test]
    fn it_walks_up_one_and_down_three_and_stops_at_a_wall() {
        // Flat ground at y 63 (feet at 64), a step at x 2, a wall from x 5.
        let solid = |x: i32, y: i32, _z: i32| y <= 63 || (x >= 2 && y <= 64) || (x >= 5 && y <= 70);
        let mut at = [0.5, 64.0, 0.5];
        let mut ys = Vec::new();
        while let Some(next) = step(at, [9.5, 64.0, 0.5], &solid) {
            at = next;
            ys.push(at[1]);
        }
        assert!(ys.contains(&65.0), "up the step");
        assert!(at[0] < 5.0 && at[0] > 4.0, "stopped at the wall: {at:?}");
        // Down a drop of three, not four.
        let pit = |depth: i32| {
            move |x: i32, y: i32, _z: i32| if x >= 1 { y <= 63 - depth } else { y <= 63 }
        };
        let down = step([0.9, 64.0, 0.5], [3.5, 64.0, 0.5], &pit(3)).unwrap();
        assert_eq!(down[1], 61.0);
        assert_eq!(step([0.9, 64.0, 0.5], [3.5, 64.0, 0.5], &pit(4)), None);
        assert_eq!(
            step([3.5, 64.0, 0.5], [3.6, 64.0, 0.5], &pit(0)),
            None,
            "arrived"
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
