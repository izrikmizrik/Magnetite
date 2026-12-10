//! A build's plan as a dense grid, on the GPU (`kernels/build.hip`) or on the CPU's threads ([`plan_cpu`],
//! the reference): a palette index (`u16`, 0 for nothing) for every block of the plan's frame. The ops are
//! the shapes a server build is mostly made of (box, cylinder, sphere, cone) and filled columns (flattening
//! and smoothing, their goal heights worked out by the caller); later ops win, as in the builder's map.
//! The builder (`horizon_client::builder`) turns a request into [`Op`]s when every op of it is one of
//! these and keeps its own code for the rest. Docs: docs/design/server-content-delivery.md §8.4.

use crate::GpuError;
use crate::hip::{Hip, Module};
use std::ffi::c_void;
use std::sync::Arc;

static HIP_BUILD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/build.hipfb"));

const OP_INTS: usize = 16;
const OP_DOUBLES: usize = 4;
const I32_MIN: i32 = i32::MIN;

/// A box's mode, as the builder's `BoxMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxMode {
    Solid,
    Hollow,
    Walls,
    Outline,
    Floor,
}

/// One op of a plan, in the builder's local coordinates. `palette` is the index (1 and up) of its block.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Box {
        lo: [i32; 3],
        hi: [i32; 3],
        mode: BoxMode,
        palette: u16,
    },
    /// `outer` and `inner` as the builder works them out from the radius.
    Cylinder {
        center: [i32; 3],
        height: i32,
        r_ceil: i32,
        outer: f64,
        inner: f64,
        hollow: bool,
        palette: u16,
    },
    Sphere {
        center: [i32; 3],
        y_start: i32,
        r_ceil: i32,
        outer: f64,
        inner: f64,
        hollow: bool,
        palette: u16,
    },
    Cone {
        center: [i32; 3],
        height: i32,
        radius: f64,
        hollow: bool,
        palette: u16,
    },
    /// Columns `x0..x0+width`, `z0..z0+depth`, row by row from `offset` in the plan's goal and ground
    /// tables: up from the ground to the goal (`dirt`, the top `palette`), or down to it (`air` above).
    Columns {
        x0: i32,
        z0: i32,
        width: i32,
        depth: i32,
        offset: i32,
        palette: u16,
        dirt: u16,
        air: u16,
    },
}

impl Op {
    fn encode(&self, ints: &mut Vec<i32>, reals: &mut Vec<f64>) {
        let mut i = [0i32; OP_INTS];
        let mut r = [0f64; OP_DOUBLES];
        match *self {
            Op::Box {
                lo,
                hi,
                mode,
                palette,
            } => {
                i[..2].copy_from_slice(&[0, i32::from(palette)]);
                i[2..5].copy_from_slice(&lo);
                i[5..8].copy_from_slice(&hi);
                i[8] = mode as i32;
            }
            Op::Cylinder {
                center,
                height,
                r_ceil,
                outer,
                inner,
                hollow,
                palette,
            } => {
                i[..2].copy_from_slice(&[1, i32::from(palette)]);
                i[2..5].copy_from_slice(&center);
                i[5..8].copy_from_slice(&[height, r_ceil, i32::from(hollow)]);
                r[..2].copy_from_slice(&[outer, inner]);
            }
            Op::Sphere {
                center,
                y_start,
                r_ceil,
                outer,
                inner,
                hollow,
                palette,
            } => {
                i[..2].copy_from_slice(&[2, i32::from(palette)]);
                i[2..5].copy_from_slice(&center);
                i[5..8].copy_from_slice(&[y_start, r_ceil, i32::from(hollow)]);
                r[..2].copy_from_slice(&[outer, inner]);
            }
            Op::Cone {
                center,
                height,
                radius,
                hollow,
                palette,
            } => {
                i[..2].copy_from_slice(&[3, i32::from(palette)]);
                i[2..5].copy_from_slice(&center);
                i[5] = height;
                i[7] = i32::from(hollow);
                r[0] = radius;
            }
            Op::Columns {
                x0,
                z0,
                width,
                depth,
                offset,
                palette,
                dirt,
                air,
            } => {
                i[..2].copy_from_slice(&[4, i32::from(palette)]);
                i[2..9].copy_from_slice(&[
                    x0,
                    z0,
                    width,
                    depth,
                    offset,
                    i32::from(dirt),
                    i32::from(air),
                ]);
            }
        }
        ints.extend_from_slice(&i);
        reals.extend_from_slice(&r);
    }
}

/// A plan: its ops, the goal and ground heights of its columns (`i32::MIN`: no ground), and its frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub goals: Vec<i32>,
    pub grounds: Vec<i32>,
    pub origin: [i32; 3],
    pub size: [usize; 3],
}

impl Plan {
    pub fn cells(&self) -> usize {
        self.size.iter().product()
    }

    /// The position of cell `i`: x fastest, then z, then y.
    pub fn position(&self, i: usize) -> [i32; 3] {
        let [sx, _, sz] = self.size;
        [
            self.origin[0] + (i % sx) as i32,
            self.origin[1] + (i / (sx * sz)) as i32,
            self.origin[2] + ((i / sx) % sz) as i32,
        ]
    }
}

/// What `op` puts at `p`, or 0: the CPU's half of `kernels/build.hip`'s `op_cell`, expression for
/// expression.
pub fn op_cell(op: &Op, goals: &[i32], grounds: &[i32], p: [i32; 3]) -> u16 {
    let [x, y, z] = p;
    match *op {
        Op::Box {
            lo,
            hi,
            mode,
            palette,
        } => {
            if x < lo[0] || y < lo[1] || z < lo[2] || x > hi[0] || y > hi[1] || z > hi[2] {
                return 0;
            }
            let on_x = x == lo[0] || x == hi[0];
            let on_y = y == lo[1] || y == hi[1];
            let on_z = z == lo[2] || z == hi[2];
            let keep = match mode {
                BoxMode::Solid => true,
                BoxMode::Hollow => on_x || on_y || on_z,
                BoxMode::Walls => on_x || on_z,
                BoxMode::Outline => (on_x as u8 + on_y as u8 + on_z as u8) >= 2,
                BoxMode::Floor => y == lo[1],
            };
            if keep { palette } else { 0 }
        }
        Op::Cylinder {
            center,
            height,
            r_ceil,
            outer,
            inner,
            hollow,
            palette,
        } => {
            let (dx, dy, dz) = (x - center[0], y - center[1], z - center[2]);
            if dx.abs() > r_ceil || dz.abs() > r_ceil || dy < 0 || dy >= height {
                return 0;
            }
            let d2 = f64::from(dx * dx + dz * dz);
            if d2 <= outer && (!hollow || d2 >= inner) {
                palette
            } else {
                0
            }
        }
        Op::Sphere {
            center,
            y_start,
            r_ceil,
            outer,
            inner,
            hollow,
            palette,
        } => {
            let (dx, dy, dz) = (x - center[0], y - center[1], z - center[2]);
            if dx.abs() > r_ceil || dz.abs() > r_ceil || dy < y_start || dy > r_ceil {
                return 0;
            }
            let d2 = f64::from(dx * dx + dy * dy + dz * dz);
            if d2 <= outer && (!hollow || d2 >= inner) {
                palette
            } else {
                0
            }
        }
        Op::Cone {
            center,
            height,
            radius,
            hollow,
            palette,
        } => {
            let (dx, dy, dz) = (x - center[0], y - center[1], z - center[2]);
            if dy < 0 || dy >= height {
                return 0;
            }
            let frac = if height == 1 {
                0.0
            } else {
                1.0 - (dy as f64) / (height as f64)
            };
            let r = radius * frac;
            let r_ceil = r.ceil() as i32;
            if dx.abs() > r_ceil || dz.abs() > r_ceil {
                return 0;
            }
            let outer = (r + 0.35).powi(2);
            let inner = (r - 0.85).max(0.0).powi(2);
            let d2 = f64::from(dx * dx + dz * dz);
            if d2 <= outer && (!hollow || d2 >= inner || dy == height - 1) {
                palette
            } else {
                0
            }
        }
        Op::Columns {
            x0,
            z0,
            width,
            depth,
            offset,
            palette,
            dirt,
            air,
        } => {
            let (cx, cz) = (x - x0, z - z0);
            if cx < 0 || cz < 0 || cx >= width || cz >= depth {
                return 0;
            }
            let column = offset as usize + cz as usize * width as usize + cx as usize;
            let (cur, goal) = (grounds[column], goals[column]);
            if cur == I32_MIN {
                return 0;
            }
            if cur < goal {
                if y <= cur || y > goal {
                    return 0;
                }
                return if y == goal { palette } else { dirt };
            }
            if cur > goal {
                if y < goal || y > cur {
                    return 0;
                }
                return if y == goal { palette } else { air };
            }
            0
        }
    }
}

/// Cell `i` of `plan`: the last op that puts something there.
pub fn cell(plan: &Plan, i: usize) -> u16 {
    let p = plan.position(i);
    plan.ops
        .iter()
        .map(|op| op_cell(op, &plan.goals, &plan.grounds, p))
        .filter(|&v| v != 0)
        .last()
        .unwrap_or(0)
}

/// The plan's grid on the CPU's threads: the reference, and what runs without a GPU.
pub fn plan_cpu(plan: &Plan) -> Vec<u16> {
    let cells = plan.cells();
    let mut out = vec![0u16; cells];
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(32);
    let chunk = cells.div_ceil(threads).max(4096);
    std::thread::scope(|s| {
        for (n, part) in out.chunks_mut(chunk).enumerate() {
            s.spawn(move || {
                for (k, v) in part.iter_mut().enumerate() {
                    *v = cell(plan, n * chunk + k);
                }
            });
        }
    });
    out
}

/// The build kernel on an AMD GPU.
pub struct HipBuild {
    hip: Arc<Hip>,
    module: Module,
}

impl HipBuild {
    pub fn new(hip: Arc<Hip>) -> Result<Self, GpuError> {
        if HIP_BUILD.is_empty() {
            return Err(GpuError::new(
                "the HIP build kernel wasn't built (no HIP SDK)",
            ));
        }
        let module = hip.load_module(HIP_BUILD)?;
        module.function("build_plan")?;
        Ok(Self { hip, module })
    }

    /// The plan's grid on the GPU; the same bits as [`plan_cpu`].
    pub fn plan(&self, plan: &Plan) -> Result<Vec<u16>, GpuError> {
        let cells = plan.cells();
        if cells == 0 {
            return Ok(Vec::new());
        }
        let size: Vec<i32> = plan
            .size
            .iter()
            .map(|&s| i32::try_from(s).map_err(|_| GpuError::new("a plan's frame is too big")))
            .collect::<Result<_, _>>()?;
        let mut ints = Vec::new();
        let mut reals = Vec::new();
        for op in &plan.ops {
            op.encode(&mut ints, &mut reals);
        }
        // Device buffers can't be empty: one unused slot each.
        let pad = |v: &[i32]| if v.is_empty() { vec![0] } else { v.to_vec() };
        let ints_d = self.hip.upload(&pad(&ints))?;
        let reals_d = self
            .hip
            .upload(if reals.is_empty() { &[0.0][..] } else { &reals })?;
        let goals_d = self.hip.upload(&pad(&plan.goals))?;
        let grounds_d = self.hip.upload(&pad(&plan.grounds))?;
        let out_d = self.hip.alloc(cells * 2)?;
        let mut ops = plan.ops.len() as i32;
        let [mut ox, mut oy, mut oz] = plan.origin;
        let (mut sx, mut sy, mut sz) = (size[0], size[1], size[2]);
        let mut args: [*mut c_void; 12] = [
            ints_d.arg(),
            reals_d.arg(),
            (&raw mut ops).cast(),
            goals_d.arg(),
            grounds_d.arg(),
            (&raw mut ox).cast(),
            (&raw mut oy).cast(),
            (&raw mut oz).cast(),
            (&raw mut sx).cast(),
            (&raw mut sy).cast(),
            (&raw mut sz).cast(),
            out_d.arg(),
        ];
        let kernel = self.module.function("build_plan")?;
        // SAFETY: the arguments match build_plan's parameters in order; the buffers outlive the launch.
        unsafe { kernel.launch(cells, 256, &mut args)? };
        let mut out = vec![0u16; cells];
        out_d.read(&mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(ops: Vec<Op>, origin: [i32; 3], size: [usize; 3]) -> Plan {
        Plan {
            ops,
            goals: vec![],
            grounds: vec![],
            origin,
            size,
        }
    }

    #[test]
    fn later_ops_win_and_threads_agree_with_one() {
        let p = plan(
            vec![
                Op::Box {
                    lo: [0, 0, 0],
                    hi: [9, 9, 9],
                    mode: BoxMode::Solid,
                    palette: 1,
                },
                Op::Sphere {
                    center: [5, 5, 5],
                    y_start: -3,
                    r_ceil: 3,
                    outer: 3.35f64.powi(2),
                    inner: 0.0,
                    hollow: false,
                    palette: 2,
                },
                Op::Box {
                    lo: [0, 0, 0],
                    hi: [9, 9, 9],
                    mode: BoxMode::Outline,
                    palette: 3,
                },
            ],
            [-2, -2, -2],
            [14, 14, 14],
        );
        let grid = plan_cpu(&p);
        let serial: Vec<u16> = (0..p.cells()).map(|i| cell(&p, i)).collect();
        assert_eq!(grid, serial);
        let at = |q: [i32; 3]| grid[(0..p.cells()).find(|&i| p.position(i) == q).unwrap()];
        assert_eq!(at([5, 5, 5]), 2, "the sphere over the box");
        assert_eq!(at([0, 0, 0]), 3, "the outline over both");
        assert_eq!(at([1, 1, 1]), 1);
        assert_eq!(at([-1, 0, 0]), 0, "outside every op");
    }

    #[test]
    fn columns_rise_to_their_goal_or_are_cut_down_to_it() {
        // Two columns: ground 60 to goal 63 (dirt 61, 62, top 63), ground 66 to goal 63 (top 63, air 64-66).
        let p = Plan {
            ops: vec![Op::Columns {
                x0: 0,
                z0: 0,
                width: 2,
                depth: 1,
                offset: 0,
                palette: 1,
                dirt: 2,
                air: 3,
            }],
            goals: vec![63, 63],
            grounds: vec![60, 66],
            origin: [0, 58, 0],
            size: [2, 10, 1],
        };
        let grid = plan_cpu(&p);
        let column = |x: i32| -> Vec<u16> {
            (0..p.cells())
                .filter(|&i| p.position(i)[0] == x)
                .map(|i| grid[i])
                .collect()
        };
        assert_eq!(column(0), [0, 0, 0, 2, 2, 1, 0, 0, 0, 0]);
        assert_eq!(column(1), [0, 0, 0, 0, 0, 1, 3, 3, 3, 0]);
    }
}
