//! Simple traced light for a server to work out and its clients to only show (docs/server.md, "Traced
//! light"): every lit cell of a volume gets a brightness and the tint of the light that reached it. It is
//! an extra on top of vanilla's light, off unless a server turns it on; vanilla's light is never changed.
//!
//! What it traces:
//! - each light source (a torch's tip, a lantern's middle, the open faces of a glowing block) casts a few
//!   rays all round, as far as its reach;
//! - the sun or the moon casts parallel rays from its real angle down through the volume's top, so a crack
//!   lets in a slanted beam rather than a column;
//! - a ray that meets a solid block bounces once off it, weaker and coloured like it (light on a red floor
//!   tints the ceiling red a little).
//!
//! Everything is whole numbers: a ray steps a quarter of a block at a time in 1/4096 block units, each cell
//! it passes through gets its share added, and sums of integers come out the same in any order. So the GPU
//! (`kernels/light.hip`, every ray a thread, atomic adds) gives these bits exactly, and [`trace_cpu`] is the
//! reference and the fallback.

/// Fixed-point units in a block.
pub const UNIT: i32 = 4096;
/// A ray's step: a quarter of a block.
pub const STEP: i32 = UNIT / 4;

/// A volume of cells, x fastest then z then y (as a chunk section's blocks), with what light needs of each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub size: [i32; 3],
    /// Whether a cell stops light (a full block), one per cell.
    pub solid: Vec<u8>,
    /// The colour of a solid cell's surface (what a bounce off it takes on), red, green, blue per cell.
    pub albedo: Vec<[u8; 3]>,
}

impl Volume {
    pub fn new(size: [i32; 3]) -> Self {
        let n = (size[0] * size[1] * size[2]) as usize;
        Self {
            size,
            solid: vec![0; n],
            albedo: vec![[128; 3]; n],
        }
    }

    pub fn cells(&self) -> usize {
        self.solid.len()
    }

    /// The index of a cell, or None outside.
    pub fn index(&self, p: [i32; 3]) -> Option<usize> {
        let [sx, sy, sz] = self.size;
        ((0..sx).contains(&p[0]) && (0..sy).contains(&p[1]) && (0..sz).contains(&p[2]))
            .then(|| (p[0] + sx * (p[2] + sz * p[1])) as usize)
    }

    pub fn set(&mut self, p: [i32; 3], albedo: [u8; 3]) {
        if let Some(i) = self.index(p) {
            self.solid[i] = 1;
            self.albedo[i] = albedo;
        }
    }
}

/// A ray to trace: where it starts (fixed point), its direction (a unit vector times [`UNIT`]), its energy
/// at the start, how far it reaches (in steps), and the colour it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ray {
    pub from: [i32; 3],
    pub dir: [i32; 3],
    pub energy: u32,
    pub steps: u32,
    pub color: [u8; 3],
}

/// A point light: where it glows (fixed point), how bright, how far (in blocks), its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub at: [i32; 3],
    pub energy: u32,
    pub reach: u32,
    pub color: [u8; 3],
}

/// The sun or the moon: the direction its light travels (a unit vector times [`UNIT`], y below 0), how
/// bright it is, and its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sky {
    pub dir: [i32; 3],
    pub energy: u32,
    pub color: [u8; 3],
}

/// The light every cell got: how much in all, and how much of each colour (both sums of the rays'
/// shares; [`level`] and [`tint`] make them what a client shows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lit {
    pub energy: Vec<u32>,
    pub rgb: Vec<[u32; 3]>,
}

impl Lit {
    pub fn new(cells: usize) -> Self {
        Self {
            energy: vec![0; cells],
            rgb: vec![[0; 3]; cells],
        }
    }
}

/// `n` directions spread evenly over the sphere (a Fibonacci spiral), as unit vectors times [`UNIT`].
/// Worked out once on the CPU and handed to the GPU as they are, so both trace the same rays.
pub fn directions(n: u32) -> Vec<[i32; 3]> {
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    (0..n)
        .map(|i| {
            let y = 1.0 - (f64::from(i) + 0.5) / f64::from(n) * 2.0;
            let r = (1.0 - y * y).sqrt();
            let a = golden * f64::from(i);
            let u = f64::from(UNIT);
            [
                (a.cos() * r * u).round() as i32,
                (y * u).round() as i32,
                (a.sin() * r * u).round() as i32,
            ]
        })
        .collect()
}

/// The rays of the lights and the sky over `volume`: `per_source` rays from each source, and for the sky
/// `sky_per_block` rays each way a block (so its square a block), down its direction, started a volume's
/// height back up it so they come in slanted, through the sides too.
pub fn rays(volume: &Volume, sources: &[Source], per_source: u32, sky: Option<Sky>, sky_per_block: i32) -> Vec<Ray> {
    let dirs = directions(per_source);
    let mut out = Vec::new();
    for s in sources {
        for d in &dirs {
            out.push(Ray {
                from: s.at,
                dir: *d,
                energy: s.energy,
                steps: s.reach * (UNIT / STEP) as u32,
                color: s.color,
            });
        }
    }
    if let Some(sky) = sky
        && sky.dir[1] < 0
    {
        let [sx, sy, sz] = volume.size;
        // Long enough to cross the volume corner to corner, slanted.
        let across = (sx + sy + sz) as u32 * (UNIT / STEP) as u32 * 2;
        // Start a volume's height up its own direction back, so slanted rays enter through the sides too.
        let back = i64::from(sy) * i64::from(UNIT) * i64::from(UNIT) / i64::from((-sky.dir[1]).max(1));
        let n = sky_per_block.clamp(1, 16);
        let reach = sx.max(sz) + sy;
        for x in -reach * n..(sx + reach) * n {
            for z in -reach * n..(sz + reach) * n {
                let top = [x * UNIT / n + UNIT / (2 * n), sy * UNIT, z * UNIT / n + UNIT / (2 * n)];
                let off = |k: usize| (i64::from(sky.dir[k]) * back / i64::from(UNIT)) as i32;
                let from = [top[0] - off(0), top[1] - off(1), top[2] - off(2)];
                out.push(Ray {
                    from,
                    dir: sky.dir,
                    energy: sky.energy,
                    steps: across,
                    color: sky.color,
                });
            }
        }
    }
    out
}

/// Floor division of fixed point to a cell.
fn cell_of(v: i32) -> i32 {
    v.div_euclid(UNIT)
}

/// Traces one ray through `volume`, adding its shares to `lit` with `add` (a plain add on one thread, an
/// atomic one on many). The CPU's half of `kernels/light.hip`'s `trace`, step for step.
pub fn trace(volume: &Volume, ray: &Ray, mut add: impl FnMut(usize, u32, [u32; 3])) {
    let mut pos = ray.from;
    let mut dir = ray.dir;
    let mut color = [u32::from(ray.color[0]), u32::from(ray.color[1]), u32::from(ray.color[2])];
    let mut energy = ray.energy;
    let mut bounced = false;
    let mut cell = [cell_of(pos[0]), cell_of(pos[1]), cell_of(pos[2])];
    let mut entered = false;
    let total = ray.steps.max(1);
    for step in 0..ray.steps {
        let next = [
            pos[0] + dir[0] / (UNIT / STEP),
            pos[1] + dir[1] / (UNIT / STEP),
            pos[2] + dir[2] / (UNIT / STEP),
        ];
        let to = [cell_of(next[0]), cell_of(next[1]), cell_of(next[2])];
        if to != cell {
            let Some(i) = volume.index(to) else {
                // Outside: a sky ray not in yet goes on, anything else that left is done.
                if entered {
                    return;
                }
                pos = next;
                cell = to;
                continue;
            };
            entered = true;
            if volume.solid[i] != 0 {
                if bounced {
                    return;
                }
                // One bounce: the direction flips on every axis whose cell changed, the energy is what the
                // surface sends back (its brightness), the colour turns toward the surface's.
                bounced = true;
                let a = volume.albedo[i];
                let a = [u32::from(a[0]), u32::from(a[1]), u32::from(a[2])];
                let back = (a[0] + a[1] + a[2]) / 3;
                // The surface's hue, its brightest channel full: how much it sends back is the energy's part.
                let top = a[0].max(a[1]).max(a[2]).max(1);
                energy = energy / 2 * back / 255;
                for k in 0..3 {
                    color[k] = (color[k] * a[k]) / top;
                    if to[k] != cell[k] {
                        dir[k] = -dir[k];
                    }
                }
                continue;
            }
            // Its share falls off linearly to nothing at its reach.
            let left = u64::from(total - step);
            let share = (u64::from(energy) * left / u64::from(total)) as u32;
            if share > 0 {
                add(
                    i,
                    share,
                    [
                        share / 255 * color[0],
                        share / 255 * color[1],
                        share / 255 * color[2],
                    ],
                );
            }
            cell = to;
        }
        pos = next;
    }
}

/// Every ray on the CPU's threads: each thread sums its own rays, then the sums are added up (the same
/// bits as one thread, or the GPU, since adds of whole numbers don't care for order).
pub fn trace_cpu(volume: &Volume, rays: &[Ray]) -> Lit {
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(16);
    let chunk = rays.len().div_ceil(threads).max(1);
    let parts: Vec<Lit> = std::thread::scope(|s| {
        let handles: Vec<_> = rays
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    let mut lit = Lit::new(volume.cells());
                    for r in part {
                        trace(volume, r, |i, e, c| {
                            lit.energy[i] = lit.energy[i].wrapping_add(e);
                            for k in 0..3 {
                                lit.rgb[i][k] = lit.rgb[i][k].wrapping_add(c[k]);
                            }
                        });
                    }
                    lit
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("a light thread panicked")).collect()
    });
    let mut lit = Lit::new(volume.cells());
    for p in parts {
        for i in 0..lit.energy.len() {
            lit.energy[i] = lit.energy[i].wrapping_add(p.energy[i]);
            for k in 0..3 {
                lit.rgb[i][k] = lit.rgb[i][k].wrapping_add(p.rgb[i][k]);
            }
        }
    }
    lit
}

/// A cell's light as a client shows it, 0 to 15: its energy over `full` (what counts as full light),
/// capped.
pub fn level(energy: u32, full: u32) -> u8 {
    (u64::from(energy) * 15 / u64::from(full.max(1))).min(15) as u8
}

/// The colour of the light that reached a cell, each channel 0 to 255 (white where none did).
pub fn tint(energy: u32, rgb: [u32; 3]) -> [u8; 3] {
    if energy < 255 {
        return [255; 3];
    }
    let per = energy / 255;
    rgb.map(|c| (c / per).min(255) as u8)
}

static HIP_LIGHT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/light.hipfb"));

/// The light kernel on an AMD GPU.
pub struct HipLight {
    hip: std::sync::Arc<crate::hip::Hip>,
    module: crate::hip::Module,
}

impl HipLight {
    pub fn new(hip: std::sync::Arc<crate::hip::Hip>) -> Result<Self, crate::GpuError> {
        if HIP_LIGHT.is_empty() {
            return Err(crate::GpuError::new("the HIP light kernel wasn't built (no HIP SDK)"));
        }
        let module = hip.load_module(HIP_LIGHT)?;
        module.function("light_trace")?;
        Ok(Self { hip, module })
    }

    /// Every ray on the GPU; the same bits as [`trace_cpu`].
    pub fn trace(&self, volume: &Volume, rays: &[Ray]) -> Result<Lit, crate::GpuError> {
        use std::ffi::c_void;
        let cells = volume.cells();
        if cells == 0 || rays.is_empty() {
            return Ok(Lit::new(cells));
        }
        let mut ints = Vec::with_capacity(rays.len() * 11);
        for r in rays {
            ints.extend_from_slice(&r.from);
            ints.extend_from_slice(&r.dir);
            ints.push(r.energy as i32);
            ints.push(r.steps as i32);
            ints.extend(r.color.iter().map(|c| i32::from(*c)));
        }
        let albedo: Vec<u8> = volume.albedo.iter().flatten().copied().collect();
        let rays_d = self.hip.upload(&ints)?;
        let solid_d = self.hip.upload(&volume.solid)?;
        let albedo_d = self.hip.upload(&albedo)?;
        let energy_d = self.hip.upload(&vec![0u32; cells])?;
        let rgb_d = self.hip.upload(&vec![0u32; cells * 3])?;
        let mut count = i32::try_from(rays.len()).map_err(|_| crate::GpuError::new("too many rays"))?;
        let [mut sx, mut sy, mut sz] = volume.size;
        let mut args: [*mut c_void; 9] = [
            rays_d.arg(),
            (&raw mut count).cast(),
            solid_d.arg(),
            albedo_d.arg(),
            (&raw mut sx).cast(),
            (&raw mut sy).cast(),
            (&raw mut sz).cast(),
            energy_d.arg(),
            rgb_d.arg(),
        ];
        let kernel = self.module.function("light_trace")?;
        // SAFETY: the arguments match light_trace's parameters in order; the buffers outlive the launch.
        unsafe { kernel.launch(rays.len(), 256, &mut args)? };
        let mut lit = Lit::new(cells);
        energy_d.read(&mut lit.energy)?;
        let mut rgb = vec![0u32; cells * 3];
        rgb_d.read(&mut rgb)?;
        for (i, c) in rgb.chunks_exact(3).enumerate() {
            lit.rgb[i] = [c[0], c[1], c[2]];
        }
        Ok(lit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(p: [f64; 3]) -> [i32; 3] {
        p.map(|v| (v * f64::from(UNIT)) as i32)
    }

    /// A closed room of stone, 9 wide, 6 high, its inside air.
    fn room() -> Volume {
        let mut v = Volume::new([11, 8, 11]);
        for x in 0..11 {
            for z in 0..11 {
                for y in 0..8 {
                    if x == 0 || x == 10 || z == 0 || z == 10 || y == 0 || y == 7 {
                        v.set([x, y, z], [128, 128, 128]);
                    }
                }
            }
        }
        v
    }

    #[test]
    fn the_directions_are_unit_and_spread() {
        let d = directions(64);
        assert_eq!(d.len(), 64);
        for v in &d {
            let len = (v.iter().map(|c| f64::from(*c).powi(2)).sum::<f64>()).sqrt();
            assert!((len - f64::from(UNIT)).abs() < 4.0, "{v:?} is {len}");
        }
        // As many go up as down.
        assert_eq!(d.iter().filter(|v| v[1] > 0).count(), 32);
    }

    #[test]
    fn a_torch_lights_near_more_than_far_and_not_past_a_wall() {
        let mut v = room();
        // A wall across the room at x 7, floor to ceiling.
        for z in 1..10 {
            for y in 1..7 {
                v.set([7, y, z], [128, 128, 128]);
            }
        }
        let torch = Source { at: at([3.5, 2.6, 5.5]), energy: 1 << 20, reach: 12, color: [255, 200, 120] };
        let lit = trace_cpu(&v, &rays(&v, &[torch], 256, None, 1));
        let e = |p: [i32; 3]| lit.energy[v.index(p).unwrap()];
        assert!(e([4, 2, 5]) > e([6, 2, 5]), "{} {}", e([4, 2, 5]), e([6, 2, 5]));
        assert!(e([6, 2, 5]) > 0);
        assert_eq!(e([8, 2, 5]), 0, "past the wall");
        assert_eq!(e([7, 2, 5]), 0, "in the wall itself");
        // The torch's colour: more red than blue.
        let t = tint(e([4, 2, 5]), lit.rgb[v.index([4, 2, 5]).unwrap()]);
        assert!(t[0] > t[2], "{t:?}");
    }

    #[test]
    fn light_on_a_red_floor_tints_the_ceiling_red() {
        let grey = |v: &mut Volume| {
            for x in 1..10 {
                for z in 1..10 {
                    v.set([x, 0, z], [128, 128, 128]);
                }
            }
        };
        let red = |v: &mut Volume| {
            for x in 1..10 {
                for z in 1..10 {
                    v.set([x, 0, z], [230, 40, 40]);
                }
            }
        };
        // A white light under the ceiling shining on the floor; the ceiling's cell beside it.
        let light = Source { at: at([5.5, 5.5, 5.5]), energy: 1 << 20, reach: 14, color: [255, 255, 255] };
        let mut a = room();
        grey(&mut a);
        let mut b = room();
        red(&mut b);
        let probe = [2, 6, 5];
        let tint_of = |v: &Volume| {
            let lit = trace_cpu(v, &rays(v, &[light], 512, None, 1));
            let i = v.index(probe).unwrap();
            tint(lit.energy[i], lit.rgb[i])
        };
        let (ta, tb) = (tint_of(&a), tint_of(&b));
        // Grey floor: the light stays white-ish; red floor: the ceiling leans red, a little.
        assert!(ta[0].abs_diff(ta[2]) < 8, "{ta:?}");
        assert!(tb[0] > tb[2] + 8, "{tb:?}");
        assert!(tb[0] > 200, "still mostly the light's own white: {tb:?}");
    }

    #[test]
    fn a_crack_in_a_roof_lets_in_a_slanted_beam() {
        // A roof at y 6 with one hole at x 5, z 5; the sun from the east, 60 degrees up.
        let mut v = Volume::new([11, 8, 11]);
        for x in 0..11 {
            for z in 0..11 {
                v.set([x, 0, z], [128, 128, 128]);
                if (x, z) != (5, 5) {
                    v.set([x, 6, z], [128, 128, 128]);
                }
                // Walls all round, so the hole is the only way in.
                if x == 0 || x == 10 || z == 0 || z == 10 {
                    for y in 1..6 {
                        v.set([x, y, z], [128, 128, 128]);
                    }
                }
            }
        }
        let sun = Sky { dir: [-UNIT / 2, -(f64::from(UNIT) * 0.866) as i32, 0], energy: 1 << 16, color: [255, 250, 235] };
        let lit = trace_cpu(&v, &rays(&v, &[], 0, Some(sun), 4));
        let e = |p: [i32; 3]| lit.energy[v.index(p).unwrap()];
        // The beam goes down and west from the hole, about 0.58 of a block west a block down: two blocks
        // under the roof it is at x 3 to 4 more than straight under the hole.
        assert!(e([4, 4, 5]) > 0);
        assert!(e([3, 3, 5]) > e([5, 3, 5]), "{} {}", e([3, 3, 5]), e([5, 3, 5]));
        // Under the roof away from the beam: dark (only the bounce off the floor).
        assert!(e([9, 3, 9]) < e([3, 3, 5]) / 4, "{} {}", e([9, 3, 9]), e([3, 3, 5]));
    }

    #[test]
    fn threads_give_the_bits_of_one_thread() {
        let v = room();
        let s = Source { at: at([5.5, 3.5, 5.5]), energy: 1 << 20, reach: 12, color: [255, 180, 90] };
        let rays = rays(&v, &[s], 300, None, 1);
        let mut one = Lit::new(v.cells());
        for r in &rays {
            trace(&v, r, |i, e, c| {
                one.energy[i] += e;
                for k in 0..3 {
                    one.rgb[i][k] += c[k];
                }
            });
        }
        assert_eq!(trace_cpu(&v, &rays), one);
    }

    #[test]
    fn levels_cap_at_fifteen() {
        assert_eq!(level(0, 100), 0);
        assert_eq!(level(50, 100), 7);
        assert_eq!(level(1000, 100), 15);
        assert_eq!(tint(0, [0; 3]), [255; 3]);
    }
}
