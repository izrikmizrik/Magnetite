//! The AI player's sight, cast off the tick from a snapshot of it (docs/design/ai-player.md):
//!
//! - *Sight rays* see blocks only, with their distance. They are a grid over the field of view whose rays reach
//!   in tiers: every ray the near tier, fewer each tier farther, the last to the render distance. A small sphere
//!   of short ones goes all round (behind, the sides, up, down).
//! - *Reaction rays* see entities only (mobs, players, arrows, items, and block entities such as chests),
//!   blocked by blocks: a sparser grid, a sphere all round, and up to [`MAX_BUNDLES`] *bundles* of a few rays
//!   at points a reflex asks for. What they report carries a deliberate error that grows with distance,
//!   smaller in a bundle, so that a dodge or a crit sometimes fails.
//!
//! Everything here is pure: the caller hands in how to read a block and the entities near, and a seed.

/// Bundles a pass may cast.
pub const MAX_BUNDLES: usize = 3;

/// A direction from yaw and pitch in vanilla's degrees (yaw 0 looks to +Z, 90 to -X; pitch 90 down).
pub fn direction(yaw: f64, pitch: f64) -> [f64; 3] {
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    [-y.sin() * p.cos(), -p.sin(), y.cos() * p.cos()]
}

/// The first solid block along a ray from `from` in unit direction `dir` within `range`: its position and
/// distance. A voxel walk (Amanatides and Woo), each block crossed once.
pub fn cast_blocks(
    from: [f64; 3],
    dir: [f64; 3],
    range: f64,
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Option<([i32; 3], f64)> {
    let mut cell = from.map(|v| v.floor() as i32);
    let step = dir.map(|d| {
        if d > 0.0 {
            1
        } else if d < 0.0 {
            -1
        } else {
            0
        }
    });
    let mut t_max = [0.0f64; 3];
    let mut t_delta = [f64::INFINITY; 3];
    for k in 0..3 {
        if dir[k] != 0.0 {
            let next = if dir[k] > 0.0 {
                f64::from(cell[k]) + 1.0
            } else {
                f64::from(cell[k])
            };
            t_max[k] = (next - from[k]) / dir[k];
            t_delta[k] = 1.0 / dir[k].abs();
        } else {
            t_max[k] = f64::INFINITY;
        }
    }
    let mut t = 0.0;
    loop {
        if solid(cell[0], cell[1], cell[2]) {
            return Some((cell, t));
        }
        let k = if t_max[0] < t_max[1] {
            if t_max[0] < t_max[2] { 0 } else { 2 }
        } else if t_max[1] < t_max[2] {
            1
        } else {
            2
        };
        t = t_max[k];
        if t > range {
            return None;
        }
        cell[k] += step[k];
        t_max[k] += t_delta[k];
    }
}

/// Where a ray enters a box (`lo`, `hi`), if it does within `range` (the slab test).
pub fn hit_box(
    from: [f64; 3],
    dir: [f64; 3],
    lo: [f64; 3],
    hi: [f64; 3],
    range: f64,
) -> Option<f64> {
    let (mut near, mut far) = (0.0f64, range);
    for k in 0..3 {
        if dir[k] == 0.0 {
            if from[k] < lo[k] || from[k] > hi[k] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[k] - from[k]) / dir[k], (hi[k] - from[k]) / dir[k]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
        if near > far {
            return None;
        }
    }
    Some(near)
}

/// An entity as reaction rays see it.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub id: i32,
    pub kind: String,
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    /// Blocks a tick.
    pub velocity: [f64; 3],
}

/// What a reaction ray reports of an entity: where it is and how it moves, as perceived (with the error).
#[derive(Clone, Debug, PartialEq)]
pub struct Sighting {
    pub id: i32,
    pub kind: String,
    pub distance: f64,
    pub center: [f64; 3],
    pub velocity: [f64; 3],
    /// Seen by a bundle's ray (the finer error).
    pub focused: bool,
}

/// One ray of a pass: its direction, how far it reaches, and whether a bundle cast it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub dir: [f64; 3],
    pub range: f64,
    pub focused: bool,
}

/// The sight grid: `columns` × `rows` over a field of view of `fov` degrees wide (and `fov * rows / columns`
/// high) around yaw and pitch, each ray's reach its tier's: the tiers are (range, every n-th ray), the first
/// reached by all. A ray takes the farthest tier its index falls on, so the far rays spread evenly.
pub fn grid(
    yaw: f64,
    pitch: f64,
    fov: f64,
    columns: usize,
    rows: usize,
    tiers: &[(f64, usize)],
) -> Vec<Ray> {
    let mut out = Vec::with_capacity(columns * rows);
    let high = fov * rows as f64 / columns as f64;
    for r in 0..rows {
        for c in 0..columns {
            let fx = (c as f64 + 0.5) / columns as f64 - 0.5;
            let fy = (r as f64 + 0.5) / rows as f64 - 0.5;
            let i = r * columns + c;
            let range = tiers
                .iter()
                .filter(|(_, every)| *every > 0 && i % every == 0)
                .map(|(range, _)| *range)
                .fold(0.0, f64::max);
            out.push(Ray {
                dir: direction(yaw + fx * fov, pitch + fy * high),
                range,
                focused: false,
            });
        }
    }
    out
}

/// `n` rays spread evenly all round (a Fibonacci sphere), each reaching `range`.
pub fn sphere(n: usize, range: f64) -> Vec<Ray> {
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / n as f64;
            let r = (1.0 - y * y).sqrt();
            let a = golden * i as f64;
            Ray {
                dir: [r * a.cos(), y, r * a.sin()],
                range,
                focused: false,
            }
        })
        .collect()
}

/// A bundle: a few rays in a small cone (`spread` degrees) from `eye` at `target`.
pub fn bundle(eye: [f64; 3], target: [f64; 3], spread: f64, range: f64) -> Vec<Ray> {
    let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
    let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
    let yaw = (-d[0].atan2(d[2])).to_degrees();
    let pitch = (-d[1].atan2(flat)).to_degrees();
    let mut out = Vec::new();
    for dy in [-1.0, 0.0, 1.0] {
        for dx in [-1.0, 0.0, 1.0] {
            out.push(Ray {
                dir: direction(yaw + dx * spread / 2.0, pitch + dy * spread / 2.0),
                range,
                focused: true,
            });
        }
    }
    out
}

/// The error's spread (σ) at `distance`: (position in blocks, direction of motion in degrees). `scale` is
/// `[ai_player] reaction_error` (1 the default, 0 none); a bundle's is a third and grows more slowly.
pub fn error_at(distance: f64, focused: bool, scale: f64) -> (f64, f64) {
    // Up close: a tenth of a block and a degree or two; at 30 blocks about 0.65 and 4 degrees, a bundle's
    // about 0.2 and 1.5.
    let (base, per_block, angle, angle_per_block) = if focused {
        (0.02, 0.006, 0.3, 0.04)
    } else {
        (0.05, 0.02, 1.0, 0.1)
    };
    let d = distance.max(0.0);
    (
        scale * (base + per_block * d),
        scale * (angle + angle_per_block * d),
    )
}

/// A small generator for the error: seeded per pass, so a test sees the same and the world never does.
pub struct Noise(u64);

impl Noise {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    /// A normal sample (Box–Muller).
    pub fn gauss(&mut self) -> f64 {
        let (u, v) = (self.next().max(1e-12), self.next());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

/// Turns `v` by about `sigma` degrees, keeping its length.
fn jitter_direction(v: [f64; 3], sigma: f64, noise: &mut Noise) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len == 0.0 || sigma == 0.0 {
        return v;
    }
    let s = sigma.to_radians();
    let w = [
        v[0] / len + noise.gauss() * s,
        v[1] / len + noise.gauss() * s,
        v[2] / len + noise.gauss() * s,
    ];
    let l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
    [w[0] / l * len, w[1] / l * len, w[2] / l * len]
}

/// The reaction rays' pass: each entity a ray reaches before any block, once (the nearest hit, a bundle's
/// first), reported with the error.
pub fn react(
    eye: [f64; 3],
    rays: &[Ray],
    entities: &[Seen],
    solid: &dyn Fn(i32, i32, i32) -> bool,
    scale: f64,
    noise: &mut Noise,
) -> Vec<Sighting> {
    let mut best: Vec<Option<(f64, bool)>> = vec![None; entities.len()];
    for ray in rays {
        let wall = cast_blocks(eye, ray.dir, ray.range, solid).map_or(ray.range, |(_, d)| d);
        for (i, e) in entities.iter().enumerate() {
            if let Some(d) = hit_box(eye, ray.dir, e.lo, e.hi, wall) {
                let better = match best[i] {
                    None => true,
                    Some((_, focused)) => ray.focused && !focused,
                };
                if better {
                    best[i] = Some((d, ray.focused));
                }
            }
        }
    }
    entities
        .iter()
        .zip(best)
        .filter_map(|(e, b)| {
            let (distance, focused) = b?;
            let (pos_sigma, angle_sigma) = error_at(distance, focused, scale);
            let center = [0, 1, 2].map(|k| (e.lo[k] + e.hi[k]) / 2.0 + noise.gauss() * pos_sigma);
            Some(Sighting {
                id: e.id,
                kind: e.kind.clone(),
                distance: (distance + noise.gauss() * pos_sigma).max(0.0),
                center,
                velocity: jitter_direction(e.velocity, angle_sigma, noise),
                focused,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(_x: i32, y: i32, _z: i32) -> bool {
        y < 64
    }

    #[test]
    fn a_ray_down_meets_the_ground_at_its_distance() {
        let hit = cast_blocks([0.5, 70.0, 0.5], [0.0, -1.0, 0.0], 32.0, &ground).unwrap();
        assert_eq!(hit.0, [0, 63, 0]);
        assert!((hit.1 - 6.0).abs() < 1e-9);
        assert_eq!(
            cast_blocks([0.5, 70.0, 0.5], [0.0, 1.0, 0.0], 32.0, &ground),
            None
        );
        assert_eq!(
            cast_blocks([0.5, 70.0, 0.5], [0.0, -1.0, 0.0], 5.0, &ground),
            None,
            "out of range"
        );
    }

    #[test]
    fn farther_tiers_get_fewer_rays_spread_evenly() {
        let rays = grid(
            0.0,
            0.0,
            90.0,
            64,
            36,
            &[(16.0, 1), (48.0, 4), (128.0, 16), (256.0, 64)],
        );
        let count = |r: f64| rays.iter().filter(|x| x.range == r).count();
        assert_eq!(rays.len(), 2304);
        assert_eq!(count(256.0), 36);
        assert_eq!(count(128.0), 144 - 36);
        assert_eq!(count(48.0), 576 - 144);
        assert_eq!(count(16.0), 2304 - 576);
        // The middle ray looks ahead (+Z).
        let ahead = direction(0.0, 0.0);
        assert!((ahead[2] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_sphere_looks_all_round() {
        let rays = sphere(64, 8.0);
        for axis in [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ] {
            let best = rays
                .iter()
                .map(|r| r.dir[0] * axis[0] + r.dir[1] * axis[1] + r.dir[2] * axis[2])
                .fold(f64::MIN, f64::max);
            assert!(best > 0.9, "a ray near {axis:?}");
        }
    }

    #[test]
    fn walls_hide_entities_and_the_error_grows_with_distance() {
        let zombie = |id, z: f64| Seen {
            id,
            kind: "minecraft:zombie".into(),
            lo: [-0.3, 64.0, z - 0.3],
            hi: [0.3, 65.95, z + 0.3],
            velocity: [0.0; 3],
        };
        let eye = [0.0, 65.62, 0.0];
        let rays = grid(0.0, 0.0, 60.0, 32, 18, &[(32.0, 1)]);
        // A wall at z 10 hides the one behind it.
        let wall = |x: i32, y: i32, z: i32| ground(x, y, z) || z == 10;
        let mut noise = Noise::new(7);
        let seen = react(
            eye,
            &rays,
            &[zombie(1, 5.0), zombie(2, 15.0)],
            &wall,
            0.0,
            &mut noise,
        );
        assert_eq!(seen.iter().map(|s| s.id).collect::<Vec<_>>(), [1]);
        assert!((seen[0].distance - 4.7).abs() < 0.2, "{}", seen[0].distance);
        let (near, near_angle) = error_at(2.0, false, 1.0);
        let (far, far_angle) = error_at(30.0, false, 1.0);
        let (focused, focused_angle) = error_at(30.0, true, 1.0);
        assert!(near < far && near_angle < far_angle);
        assert!(
            focused < far / 2.0 && focused_angle < far_angle / 2.0,
            "a bundle sees finer"
        );
        assert_eq!(error_at(30.0, false, 0.0), (0.0, 0.0));
    }

    #[test]
    fn a_bundle_sees_finer_than_the_grid() {
        let arrow = Seen {
            id: 9,
            kind: "minecraft:arrow".into(),
            lo: [-0.25, 65.0, 19.75],
            hi: [0.25, 65.5, 20.25],
            velocity: [0.0, 0.0, -3.0],
        };
        let eye = [0.0, 65.62, 0.0];
        let rays = bundle(eye, [0.0, 65.25, 20.0], 2.0, 32.0);
        let mut noise = Noise::new(3);
        let seen = react(eye, &rays, &[arrow], &ground, 0.0, &mut noise);
        assert!(seen[0].focused);
        assert!(
            (seen[0].distance - 19.7).abs() < 0.2,
            "{}",
            seen[0].distance
        );
    }
}
