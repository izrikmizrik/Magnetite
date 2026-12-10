//! A build request as a dense grid plan (`horizon_gpu::build`): what the GPU, or the CPU's threads without
//! one, works out for a big build instead of [`super::rasterize`]'s map of a string a block. Only requests
//! made wholly of what the grid knows go this way: boxes (any mode, no filter), cylinders, spheres, cones and
//! flattening or smoothing, each of one block (no palette, gradient or pattern). Anything else is
//! [`super::rasterize`]'s, unchanged. The same request gives the same blocks either way
//! (`the_grid_places_what_rasterize_places`).

use super::{
    BlockSpec, BoxMode, BuildOp, BuildRequest, FilterMode, TerraformAction, minmax3,
    normalize_rotation, transform_local,
};
use horizon_gpu::build::{BoxMode as GridBox, Op, Plan};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The build kernel, opened once: on with `HORIZON_GPU` (as the terrain's), None without a HIP device.
static GPU: OnceLock<Option<horizon_gpu::build::HipBuild>> = OnceLock::new();

/// The plan's grid, and who worked it out: the GPU when it is on and can, else the CPU's threads (the same
/// bits either way: `horizon-gpu/tests/hip_build.rs`).
pub fn cells(plan: &Plan) -> (Vec<u16>, &'static str) {
    if crate::gpu_density::wanted()
        && let Some(gpu) = GPU.get_or_init(|| {
            horizon_gpu::hip::Hip::open()
                .and_then(horizon_gpu::build::HipBuild::new)
                .map_err(|e| log::info!("Horizon: builds plan on the CPU: {e}"))
                .ok()
        })
    {
        match gpu.plan(plan) {
            Ok(cells) => return (cells, "gpu"),
            Err(e) => log::warn!("Horizon: a build's plan falls back to the CPU: {e}"),
        }
    }
    (horizon_gpu::build::plan_cpu(plan), "cpu")
}

/// A request's grid plan and its palette: index 1 is `palette[0]`.
pub struct GridPlan {
    pub plan: Plan,
    pub palette: Vec<String>,
}

impl GridPlan {
    /// The blocks the grid places, in world coordinates, with their names: what [`super::rasterize`] gives,
    /// as a list.
    pub fn blocks(
        &self,
        request: &BuildRequest,
        grid: &[u16],
    ) -> Result<Vec<([i32; 3], &str)>, String> {
        let rot = normalize_rotation(request.rotation)?;
        let mut out = Vec::new();
        for (i, &v) in grid.iter().enumerate() {
            if v == 0 {
                continue;
            }
            let t = transform_local(self.plan.position(i), request.mirror, rot);
            let p = [
                request.origin[0] + t[0],
                request.origin[1] + t[1],
                request.origin[2] + t[2],
            ];
            out.push((p, self.palette[usize::from(v) - 1].as_str()));
        }
        Ok(out)
    }

    /// The world position of grid cell `i` (`rot` from the request's rotation).
    pub fn world_pos(&self, request: &BuildRequest, rot: i32, i: usize) -> [i32; 3] {
        let t = transform_local(self.plan.position(i), request.mirror, rot);
        [
            request.origin[0] + t[0],
            request.origin[1] + t[1],
            request.origin[2] + t[2],
        ]
    }

    /// The world box the grid's frame covers, lowest corner and highest: a quarter turn or a mirror keeps a
    /// box a box, so its corners say.
    pub fn world_bounds(&self, request: &BuildRequest) -> Result<([i32; 3], [i32; 3]), String> {
        let rot = normalize_rotation(request.rotation)?;
        let lo = self.plan.origin;
        let hi = [0, 1, 2].map(|k| lo[k] + self.plan.size[k] as i32 - 1);
        let mut out: Option<([i32; 3], [i32; 3])> = None;
        for corner in 0..8 {
            let p = [0, 1, 2].map(|k| if corner >> k & 1 == 0 { lo[k] } else { hi[k] });
            let t = transform_local(p, request.mirror, rot);
            let w = [
                request.origin[0] + t[0],
                request.origin[1] + t[1],
                request.origin[2] + t[2],
            ];
            out = Some(match out {
                None => (w, w),
                Some((a, b)) => (
                    [0, 1, 2].map(|k| a[k].min(w[k])),
                    [0, 1, 2].map(|k| b[k].max(w[k])),
                ),
            });
        }
        out.ok_or_else(|| "an empty frame".to_owned())
    }
}

fn single(spec: &BlockSpec) -> Option<&str> {
    match spec {
        BlockSpec::Single(s) if !s.trim().is_empty() => Some(s.as_str()),
        _ => None,
    }
}

/// The grid plan of `request` on the ground `surface_y` answers, or None when the request has an op the grid
/// doesn't know (then [`super::rasterize`] plans it).
pub fn grid_plan(
    request: &BuildRequest,
    surface_y: &dyn Fn(i32, i32) -> Option<i32>,
) -> Option<GridPlan> {
    let rot = normalize_rotation(request.rotation).ok()?;
    let mut palette: Vec<String> = Vec::new();
    let mut index = |name: &str| -> Option<u16> {
        if let Some(i) = palette.iter().position(|p| p == name) {
            return u16::try_from(i + 1).ok();
        }
        palette.push(name.to_owned());
        u16::try_from(palette.len()).ok()
    };
    let mut ops = Vec::new();
    let mut goals = Vec::new();
    let mut grounds = Vec::new();
    let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
    let mut grow = |a: [i32; 3], b: [i32; 3]| {
        for k in 0..3 {
            lo[k] = lo[k].min(a[k]);
            hi[k] = hi[k].max(b[k]);
        }
    };
    for op in &request.ops {
        match op {
            BuildOp::Box {
                from,
                to,
                block,
                mode,
                filter,
                replace,
            } => {
                if *filter != FilterMode::All || replace.is_some() {
                    return None;
                }
                let (a, b) = minmax3(*from, *to);
                let mode = match mode {
                    BoxMode::Solid => GridBox::Solid,
                    BoxMode::Hollow => GridBox::Hollow,
                    BoxMode::Walls => GridBox::Walls,
                    BoxMode::Outline => GridBox::Outline,
                    BoxMode::Floor => GridBox::Floor,
                };
                grow(a, b);
                ops.push(Op::Box {
                    lo: a,
                    hi: b,
                    mode,
                    palette: index(single(block)?)?,
                });
            }
            BuildOp::Cylinder {
                center,
                radius,
                height,
                block,
                hollow,
            } => {
                if *radius < 0.0 || *height <= 0 {
                    return None;
                }
                let r_ceil = radius.ceil() as i32;
                grow(
                    [center[0] - r_ceil, center[1], center[2] - r_ceil],
                    [
                        center[0] + r_ceil,
                        center[1] + height - 1,
                        center[2] + r_ceil,
                    ],
                );
                ops.push(Op::Cylinder {
                    center: *center,
                    height: *height,
                    r_ceil,
                    outer: (radius + 0.35) * (radius + 0.35),
                    inner: (radius - 0.65).max(0.0).powi(2),
                    hollow: *hollow,
                    palette: index(single(block)?)?,
                });
            }
            BuildOp::Sphere {
                center,
                radius,
                block,
                hollow,
                dome,
            } => {
                if *radius < 0.0 {
                    return None;
                }
                let r_ceil = radius.ceil() as i32;
                let y_start = if *dome { 0 } else { -r_ceil };
                grow(
                    [center[0] - r_ceil, center[1] + y_start, center[2] - r_ceil],
                    [center[0] + r_ceil, center[1] + r_ceil, center[2] + r_ceil],
                );
                ops.push(Op::Sphere {
                    center: *center,
                    y_start,
                    r_ceil,
                    outer: (radius + 0.35).powi(2),
                    inner: (radius - 0.85).max(0.0).powi(2),
                    hollow: *hollow,
                    palette: index(single(block)?)?,
                });
            }
            BuildOp::Cone {
                center,
                radius,
                height,
                block,
                hollow,
            } => {
                if *radius < 0.0 || *height <= 0 {
                    return None;
                }
                let r_ceil = radius.ceil() as i32;
                grow(
                    [center[0] - r_ceil, center[1], center[2] - r_ceil],
                    [
                        center[0] + r_ceil,
                        center[1] + height - 1,
                        center[2] + r_ceil,
                    ],
                );
                ops.push(Op::Cone {
                    center: *center,
                    height: *height,
                    radius: *radius,
                    hollow: *hollow,
                    palette: index(single(block)?)?,
                });
            }
            BuildOp::Terraform {
                from,
                to,
                action,
                target_y,
                block,
                blend,
            } => {
                let action = *action;
                if !matches!(action, TerraformAction::Flatten | TerraformAction::Smooth) {
                    return None;
                }
                let top = match block {
                    Some(spec) => single(spec)?.to_owned(),
                    None => "minecraft:grass_block".to_owned(),
                };
                let blend = blend.unwrap_or(0).clamp(0, 16);
                let (a, b) = minmax3(*from, *to);
                let (x0, x1, z0, z1) = (a[0] - blend, b[0] + blend, a[2] - blend, b[2] + blend);
                // The ground as the builder reads it: through the request's transform, in local heights.
                let mut heights: BTreeMap<[i32; 2], i32> = BTreeMap::new();
                let (mut sum, mut count) = (0i64, 0i64);
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        let wp = transform_local([x, 0, z], request.mirror, rot);
                        if let Some(sy) =
                            surface_y(request.origin[0] + wp[0], request.origin[2] + wp[2])
                        {
                            let ly = sy - request.origin[1];
                            heights.insert([x, z], ly);
                            if (a[0]..=b[0]).contains(&x) && (a[2]..=b[2]).contains(&z) {
                                sum += i64::from(ly);
                                count += 1;
                            }
                        }
                    }
                }
                if count == 0 {
                    // The builder's error ("no loaded terrain") is the builder's to give.
                    return None;
                }
                let desired = target_y.unwrap_or((sum as f64 / count as f64).round() as i32);
                // Flattening covers the blend ring too; smoothing its own area.
                let (cx0, cx1, cz0, cz1) = match action {
                    TerraformAction::Flatten => (x0, x1, z0, z1),
                    _ => (a[0], b[0], a[2], b[2]),
                };
                let offset = i32::try_from(goals.len()).ok()?;
                let (mut y_lo, mut y_hi) = (i32::MAX, i32::MIN);
                for z in cz0..=cz1 {
                    for x in cx0..=cx1 {
                        let Some(&cur) = heights.get(&[x, z]) else {
                            goals.push(0);
                            grounds.push(i32::MIN);
                            continue;
                        };
                        let goal = match action {
                            TerraformAction::Flatten => {
                                let dx = if x < a[0] {
                                    a[0] - x
                                } else if x > b[0] {
                                    x - b[0]
                                } else {
                                    0
                                };
                                let dz = if z < a[2] {
                                    a[2] - z
                                } else if z > b[2] {
                                    z - b[2]
                                } else {
                                    0
                                };
                                let dist = dx.max(dz);
                                if dist == 0 || blend == 0 {
                                    desired
                                } else {
                                    let t = (dist as f64) / (blend as f64 + 1.0);
                                    (desired as f64 * (1.0 - t) + cur as f64 * t).round() as i32
                                }
                            }
                            _ => {
                                let (mut n_sum, mut n_cnt) = (0i32, 0i32);
                                for nz in (z - 1)..=(z + 1) {
                                    for nx in (x - 1)..=(x + 1) {
                                        if let Some(&h) = heights.get(&[nx, nz]) {
                                            n_sum += h;
                                            n_cnt += 1;
                                        }
                                    }
                                }
                                (f64::from(n_sum) / f64::from(n_cnt.max(1))).round() as i32
                            }
                        };
                        goals.push(goal);
                        grounds.push(cur);
                        y_lo = y_lo.min(cur.min(goal));
                        y_hi = y_hi.max(cur.max(goal));
                    }
                }
                if y_lo <= y_hi {
                    grow([cx0, y_lo, cz0], [cx1, y_hi, cz1]);
                }
                ops.push(Op::Columns {
                    x0: cx0,
                    z0: cz0,
                    width: cx1 - cx0 + 1,
                    depth: cz1 - cz0 + 1,
                    offset,
                    palette: index(&top)?,
                    dirt: index("minecraft:dirt")?,
                    air: index("minecraft:air")?,
                });
            }
            _ => return None,
        }
    }
    if ops.is_empty() || lo[0] > hi[0] {
        return None;
    }
    let size = [0, 1, 2].map(|k| (hi[k] - lo[k] + 1) as usize);
    Some(GridPlan {
        plan: Plan {
            ops,
            goals,
            grounds,
            origin: lo,
            size,
        },
        palette,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ground(x: i32, z: i32) -> Option<i32> {
        if (x + 2 * z).rem_euclid(17) == 0 {
            None
        } else {
            Some(60 + (x * 3 + z * 5).rem_euclid(11))
        }
    }

    /// Every block the grid places is what rasterize places, and nothing more.
    fn same(request: serde_json::Value) {
        let request: BuildRequest = serde_json::from_value(request).unwrap();
        let grid = grid_plan(&request, &ground).expect("the grid knows these ops");
        let cells = horizon_gpu::build::plan_cpu(&grid.plan);
        let mut ours: Vec<([i32; 3], String)> = grid
            .blocks(&request, &cells)
            .unwrap()
            .into_iter()
            .map(|(p, b)| (p, b.to_owned()))
            .collect();
        ours.sort();
        let theirs: Vec<([i32; 3], String)> = super::super::rasterize(&request, &ground, 1 << 24)
            .unwrap()
            .into_iter()
            .map(|(p, v)| (p, v.block))
            .collect();
        assert_eq!(ours.len(), theirs.len());
        assert_eq!(ours, theirs);
    }

    #[test]
    fn the_grid_places_what_rasterize_places() {
        same(
            json!({ "ops": [{ "op": "box", "from": [0, 60, 0], "to": [20, 70, 9], "block": "stone", "mode": "hollow" }] }),
        );
        same(
            json!({ "origin": [5, 3, -9], "rotation": 90, "mirror": "left_right", "ops": [
                { "op": "box", "from": [0, 60, 0], "to": [12, 64, 7], "block": "stone", "mode": "outline" },
                { "op": "cylinder", "center": [4, 60, 4], "radius": 5.5, "height": 9, "block": "glass", "hollow": true },
                { "op": "sphere", "center": [6, 70, 6], "radius": 6.2, "block": "oak_planks", "dome": true },
                { "op": "cone", "center": [0, 64, 0], "radius": 7.3, "height": 11, "block": "red_wool", "hollow": true }
            ]}),
        );
        same(
            json!({ "ops": [{ "op": "terraform", "from": [-10, 0, -10], "to": [25, 0, 20], "action": "flatten", "blend": 4 }] }),
        );
        same(
            json!({ "ops": [{ "op": "terraform", "from": [-10, 0, -10], "to": [25, 0, 20], "action": "flatten", "target_y": 64, "block": "sand" }] }),
        );
        same(json!({ "rotation": 270, "ops": [
            { "op": "terraform", "from": [0, 0, 0], "to": [30, 0, 30], "action": "smooth" },
            { "op": "box", "from": [5, 62, 5], "to": [9, 70, 9], "block": "stone" }
        ]}));
    }

    #[test]
    fn what_the_grid_doesnt_know_stays_with_rasterize() {
        let palette: BuildRequest = serde_json::from_value(json!({ "ops": [
            { "op": "box", "from": [0, 0, 0], "to": [3, 3, 3], "block": { "palette": [{ "block": "stone", "weight": 1 }] } }
        ]})).unwrap();
        assert!(grid_plan(&palette, &ground).is_none());
        let road: BuildRequest = serde_json::from_value(json!({ "ops": [
            { "op": "road", "points": [[0, 0], [9, 0]], "block": "stone" }
        ]}))
        .unwrap();
        assert!(grid_plan(&road, &ground).is_none());
    }
}
