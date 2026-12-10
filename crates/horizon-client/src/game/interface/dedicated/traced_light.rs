//! The server's traced light over a piece of its world (`horizon_client::traced_light`, design §8.5): read
//! from the world's blocks, traced on the GPU or the CPU, kept while nothing in it changes. Worked out again
//! only when it must: a block of the piece changed (a light set or broken, a wall built in its rays' way) or
//! the sun moved on. `horizon-ctl traced-light {"at": [x, y, z], "radius": r}` asks for one and says what it
//! got; sending it to the clients and showing it there come next.

use crate::game::Game;
use horizon_client::blocks::MAP_COLORS;
use horizon_client::traced_light::{
    Cell, FULL_SOURCE, glow_point, level, rays, scene, sky_at, smooth, tint, trace,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

/// Rays a light casts.
const RAYS_PER_SOURCE: u32 = 64;
/// Sky rays each way a block.
const SKY_PER_BLOCK: i32 = 2;
/// The energy of a sky ray: a sixteenth of a full light's, as many come down a block.
const SKY_ENERGY: u32 = FULL_SOURCE / 16;
/// What counts as full light (level 15) in a cell: about what a cell beside a torch gets.
pub(super) const FULL_CELL: u32 = FULL_SOURCE * 4;
/// The sun counts as moved on every this many ticks (a degree and a half of its arc).
const SKY_TICKS: i64 = 100;
/// The biggest piece asked for, each way from its middle.
const MAX_RADIUS: i32 = 32;

/// A piece's light as last worked out, and what it was worked out from.
struct Piece {
    origin: [i32; 3],
    size: [i32; 3],
    blocks: u64,
    sky: i64,
    levels: Vec<u8>,
    tints: Vec<[u8; 3]>,
    traced_by: &'static str,
    rays: usize,
    millis: f64,
}

thread_local! {
    static PIECES: RefCell<HashMap<([i32; 3], i32), Piece>> = RefCell::new(HashMap::new());
    /// Whether the server sends its Horizon players their traced light (`traced-light {"send": true}`).
    static SENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What each player was last sent, by section: the hash of its bytes.
    static SENT: RefCell<HashMap<u128, HashMap<[i32; 3], u64>>> = RefCell::new(HashMap::new());
    static TICKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Ticks between two looks at what a player's light should be.
const SEND_EVERY: u64 = 20;

impl Game<'_> {
    /// What the light needs of the block at `p`.
    fn traced_light_cell(&self, p: [i32; 3]) -> Cell {
        let state = self.world.block(p[0], p[1], p[2]);
        let facts = self.res.facts().get(state);
        let id = usize::from(facts.map_color);
        let color = if id == 0 || id >= MAP_COLORS.len() {
            [0; 3]
        } else {
            let c = MAP_COLORS[id];
            [(c >> 16 & 255) as u8, (c >> 8 & 255) as u8, (c & 255) as u8]
        };
        Cell {
            solid: facts.solid_render,
            color,
            emission: facts.emission,
            glow_at: (facts.emission > 0 && !facts.solid_render).then(|| glow_point(&facts.name)),
        }
    }

    /// The piece `key` of `size` cells at `origin` worked out, unless what it was worked out from (its
    /// blocks, the sun's place) is unchanged: whether it was. `open_sky`: the piece reaches the top of its
    /// ground, so the sky lights it (under a deep roof only its lights do).
    fn traced_piece(
        &mut self,
        key: ([i32; 3], i32),
        origin: [i32; 3],
        size: [i32; 3],
        open_sky: bool,
    ) -> bool {
        // What it is worked out from: every block's state, and the sun's place.
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for y in 0..size[1] {
            for z in 0..size[2] {
                for x in 0..size[0] {
                    let s = self
                        .world
                        .block(origin[0] + x, origin[1] + y, origin[2] + z);
                    hash = (hash ^ u64::from(s.0)).wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        let day = self.world.day_time;
        let sky_key = day.rem_euclid(24000) / SKY_TICKS;
        let cached = PIECES.with_borrow(|p| {
            p.get(&key)
                .is_some_and(|p| p.blocks == hash && p.sky == sky_key && p.size == size)
        });
        if !cached {
            let started = std::time::Instant::now();
            let (volume, sources) = scene(origin, size, &|p| self.traced_light_cell(p));
            let sky = open_sky
                .then(|| sky_at(sky_key * SKY_TICKS, SKY_ENERGY))
                .flatten();
            let rays = rays(&volume, &sources, RAYS_PER_SOURCE, sky, SKY_PER_BLOCK);
            let (lit, by) = trace(&volume, &rays);
            // Averaged with the neighbours: few rays far from a light read as an even glow, not specks.
            let lit = smooth(volume.size, &lit);
            let levels = lit.energy.iter().map(|e| level(*e, FULL_CELL)).collect();
            let tints = lit
                .energy
                .iter()
                .zip(&lit.rgb)
                .map(|(e, c)| tint(*e, *c))
                .collect();
            let piece = Piece {
                origin,
                size,
                blocks: hash,
                sky: sky_key,
                levels,
                tints,
                traced_by: by,
                rays: rays.len(),
                millis: started.elapsed().as_secs_f64() * 1000.0,
            };
            PIECES.with_borrow_mut(|p| {
                // A few pieces kept: the oldest go first.
                if p.len() >= 64 {
                    p.clear();
                }
                p.insert(key, piece);
            });
        }
        cached
    }

    /// `traced-light`: the light of the piece around `at`, worked out if it must be.
    pub(super) fn traced_light_request(&mut self, rest: &str) -> Value {
        let input: Value = match serde_json::from_str(rest) {
            Ok(v) => v,
            Err(e) => return json!({ "error": format!("not JSON: {e}") }),
        };
        if let Some(on) = input["send"].as_bool() {
            SENDING.set(on);
            if !on {
                SENT.with_borrow_mut(HashMap::clear);
            }
            return json!({ "ok": true, "sending": on });
        }
        let Some(at) = input["at"].as_array().and_then(|a| {
            let v: Vec<i32> = a
                .iter()
                .filter_map(|v| v.as_i64().map(|v| v as i32))
                .collect();
            <[i32; 3]>::try_from(v).ok()
        }) else {
            return json!({ "error": "at is [x, y, z]" });
        };
        let radius = input["radius"]
            .as_i64()
            .unwrap_or(16)
            .clamp(1, i64::from(MAX_RADIUS)) as i32;
        // Up to the highest block of the piece, so what stands over it shades it from the sky.
        let mut top = at[1] + radius;
        for x in (at[0] - radius..=at[0] + radius).step_by(4) {
            for z in (at[2] - radius..=at[2] + radius).step_by(4) {
                if let Some(y) = self.surface_y_at(x, z) {
                    top = top.max(y + 1);
                }
            }
        }
        let origin = [at[0] - radius, at[1] - radius, at[2] - radius];
        let size = [
            2 * radius + 1,
            (top - origin[1] + 1).min(4 * MAX_RADIUS),
            2 * radius + 1,
        ];
        let key = (at, radius);
        let open_sky = top - origin[1] + 1 <= 4 * MAX_RADIUS;
        let cached = self.traced_piece(key, origin, size, open_sky);
        PIECES.with_borrow(|p| {
            let piece = &p[&key];
            let mut counts = [0usize; 16];
            for l in &piece.levels {
                counts[usize::from(*l)] += 1;
            }
            let i = |q: [i32; 3]| {
                let r = [q[0] - piece.origin[0], q[1] - piece.origin[1], q[2] - piece.origin[2]];
                ((0..piece.size[0]).contains(&r[0]) && (0..piece.size[1]).contains(&r[1]) && (0..piece.size[2]).contains(&r[2]))
                    .then(|| (r[0] + piece.size[0] * (r[2] + piece.size[2] * r[1])) as usize)
            };
            let probe = input["probe"]
                .as_array()
                .and_then(|a| {
                    let v: Vec<i32> = a.iter().filter_map(|v| v.as_i64().map(|v| v as i32)).collect();
                    <[i32; 3]>::try_from(v).ok()
                })
                .unwrap_or(at);
            json!({
                "cached": cached,
                "traced_by": piece.traced_by,
                "rays": piece.rays,
                "millis": piece.millis,
                "origin": piece.origin,
                "size": piece.size,
                "levels": counts,
                "probe": i(probe).map(|i| json!({ "at": probe, "level": piece.levels[i], "tint": piece.tints[i] })),
            })
        })
    }

    /// Once a tick: every [`SEND_EVERY`] ticks, when sending is on, each Horizon player's 27 sections round it
    /// worked out (from the cache when nothing changed) and the ones that differ from what it has sent.
    pub(super) fn tick_traced_light(&mut self) {
        if !SENDING.get() {
            return;
        }
        let tick = TICKS.get() + 1;
        TICKS.set(tick);
        if tick % SEND_EVERY != 0 {
            return;
        }
        let players: Vec<(u128, [i32; 3])> = self.lan.as_ref().map_or_else(Vec::new, |h| {
            h.hub
                .guests
                .iter()
                .filter(|g| g.brand == "horizon" && g.placed && !g.dead)
                .map(|g| {
                    (
                        g.uuid,
                        [
                            (g.position[0].floor() as i32) >> 4,
                            (g.position[1].floor() as i32) >> 4,
                            (g.position[2].floor() as i32) >> 4,
                        ],
                    )
                })
                .collect()
        });
        SENT.with_borrow_mut(|s| s.retain(|u, _| players.iter().any(|p| p.0 == *u)));
        for (uuid, sec) in players {
            let origin = [(sec[0] - 1) * 16, (sec[1] - 1) * 16, (sec[2] - 1) * 16];
            // Up to the ground's top over it, so what stands over it shades it from the sky.
            let mut top = origin[1] + 47;
            for x in (origin[0]..origin[0] + 48).step_by(8) {
                for z in (origin[2]..origin[2] + 48).step_by(8) {
                    if let Some(y) = self.surface_y_at(x, z) {
                        top = top.max(y + 1);
                    }
                }
            }
            let height = (top - origin[1] + 1).min(4 * MAX_RADIUS);
            let open_sky = top - origin[1] + 1 <= 4 * MAX_RADIUS;
            let key = (origin, -1);
            self.traced_piece(key, origin, [48, height, 48], open_sky);
            let mut out = Vec::new();
            PIECES.with_borrow(|p| {
                let piece = &p[&key];
                for dy in 0..3 {
                    for dz in 0..3 {
                        for dx in 0..3 {
                            let mut levels =
                                Vec::with_capacity(horizon_client::traced_light::SECTION);
                            let mut tints =
                                Vec::with_capacity(horizon_client::traced_light::SECTION);
                            for y in 0..16 {
                                for z in 0..16 {
                                    for x in 0..16 {
                                        let (px, py, pz) = (dx * 16 + x, dy * 16 + y, dz * 16 + z);
                                        let i = (px + 48 * (pz + 48 * py)) as usize;
                                        levels.push(piece.levels[i]);
                                        tints.push(piece.tints[i]);
                                    }
                                }
                            }
                            let packed =
                                horizon_client::traced_light::pack_section(&levels, &tints);
                            let mut h = 0xcbf2_9ce4_8422_2325u64;
                            for b in &packed {
                                h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
                            }
                            out.push((
                                [sec[0] - 1 + dx, sec[1] - 1 + dy, sec[2] - 1 + dz],
                                packed,
                                h,
                            ));
                        }
                    }
                }
            });
            let fresh: Vec<_> = SENT.with_borrow_mut(|s| {
                let sent = s.entry(uuid).or_default();
                // What is behind it is forgotten (its client drops it too), so it goes again on the way back.
                sent.retain(|k, _| (0..3).all(|i| (k[i] - sec[i]).abs() <= 1));
                out.into_iter()
                    .filter(|(at, _, h)| sent.insert(*at, *h) != Some(*h))
                    .collect()
            });
            let Some(host) = self.lan.as_ref() else {
                return;
            };
            let Some(g) = host.hub.guests.iter().find(|g| g.uuid == uuid) else {
                continue;
            };
            for (at, packed, _) in fresh {
                g.send(
                    &horizon_protocol::packets::play::Clientbound::CustomPayload(
                        horizon_protocol::packets::configuration::CustomPayload {
                            channel: horizon_client::traced_light::CHANNEL.into(),
                            data: horizon_client::traced_light::encode(at, Some(&packed)),
                        },
                    ),
                );
            }
        }
    }
}
