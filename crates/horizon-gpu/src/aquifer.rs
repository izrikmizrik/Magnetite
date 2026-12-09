//! The noise aquifer on a GPU (stage 5c): every block's substance of whole
//! chunks, bit for bit with horizon-world's `NoiseBasedAquifer`.
//!
//! Steps, all in device memory: the terrain density and the barrier noise over
//! the chunks' volumes; the aquifer cells' random locations; the floodedness,
//! exclusion, spread and lava noises at them; their fluid statuses; then each
//! block's answer. `surface_level` (a search down for the top surface) is the
//! caller's: the CPU computes the columns [`AquiferGrid::surface_columns`] names.
use crate::{
    GpuError,
    density::{DensityProfile, DensityProgram, DeviceProgram, HipDensity, Unsupported},
    hip::Module,
};
use horizon_core::density::DensitySampler;
use std::{ffi::c_void, sync::Arc};

static HIP_AQUIFER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/aquifer.hipfb"));

/// Threads a block for the aquifer kernels.
const BLOCK: u32 = 64;

/// What the aquifer needs besides its noises (horizon-world's `AquiferGpuParams`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AquiferParams {
    /// The aquifer's Xoroshiro positional random.
    pub random: (u64, u64),
    pub sea_level: i32,
    pub default_fluid: u32,
    pub lava: u32,
    pub air: u32,
    pub disabled: bool,
    /// Air, water, lava for each of `default_fluid`, `lava`, `air`.
    pub classes: [[bool; 3]; 3],
}

/// The aquifer's five noise programs, in `AquiferField` order without the
/// surface level: barrier, floodedness, spread, lava, exclusion.
pub struct AquiferPrograms {
    programs: [DensityProgram; 5],
}

impl AquiferPrograms {
    /// The six samplers in `AquiferField::ALL` order; the last, the surface
    /// level, stays on the CPU.
    pub fn compile(samplers: &[Arc<dyn DensitySampler>; 6]) -> Result<Self, Unsupported> {
        let programs = [
            DensityProgram::compile(&samplers[0])?,
            DensityProgram::compile(&samplers[1])?,
            DensityProgram::compile(&samplers[2])?,
            DensityProgram::compile(&samplers[3])?,
            DensityProgram::compile(&samplers[4])?,
        ];
        if programs.iter().any(|p| p.slot_count() > 0) {
            return Err(Unsupported("an aquifer noise with interpolation".into()));
        }
        Ok(Self { programs })
    }
}

/// [`AquiferPrograms`] in device memory.
pub struct DeviceAquifer {
    programs: [DeviceProgram; 5],
    params: AquiferParams,
}

/// The cell grid and surface table of a chunk volume `height` blocks from `min_y`,
/// the same shape for every chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct AquiferGrid {
    gsy: i32,
    gy0: i32,
    qx0_offset: i32,
    qz0_offset: i32,
    tqx: i32,
    tqz: i32,
}

impl AquiferGrid {
    pub fn new(min_y: i32, height: usize) -> Self {
        let max_y = min_y.wrapping_add(height as i32 - 1);
        let gy0 = min_y.wrapping_add(1).div_euclid(12).wrapping_sub(1);
        let gy1 = max_y.wrapping_add(1).div_euclid(12).wrapping_add(1);
        // A chunk at x = 16k: cells k-1 to k+1, locations up to 9 blocks into the
        // last; the surface probes reach 3 cells west, 1 east and 1 either way in z.
        let (low_x, high_x) = (Self::cell_low(0), Self::cell_low(0) + 2);
        let qx0 = (low_x.wrapping_shl(4) - 48) >> 2;
        let qx1 = (high_x.wrapping_shl(4) + 9 + 16) >> 2;
        let qz0 = (low_x.wrapping_shl(4) - 16) >> 2;
        let qz1 = qx1;
        Self {
            gsy: gy1 - gy0 + 1,
            gy0,
            qx0_offset: qx0,
            qz0_offset: qz0,
            tqx: qx1 - qx0 + 1,
            tqz: qz1 - qz0 + 1,
        }
    }

    /// The first cell x (or z) of a chunk at block `origin`.
    fn cell_low(origin: i32) -> i32 {
        origin.wrapping_sub(5) >> 4
    }

    /// Cells a chunk.
    pub fn cells(&self) -> usize {
        9 * self.gsy as usize
    }

    /// The columns of a chunk's surface table (block coordinates on the quart
    /// lattice), row by row in z: the CPU computes these levels.
    pub fn surface_columns(&self, origin: [i32; 3]) -> Vec<[i32; 2]> {
        let (bx, bz) = (
            (origin[0] >> 2) + self.qx0_offset,
            (origin[2] >> 2) + self.qz0_offset,
        );
        (0..self.tqz)
            .flat_map(|z| (0..self.tqx).map(move |x| [(bx + x) << 2, (bz + z) << 2]))
            .collect()
    }

    /// The aquifer's skip height (`NoiseBasedAquifer::new`) from a chunk's table.
    pub fn skip_above_y(&self, origin: [i32; 3], table: &[i32]) -> i32 {
        let low = [Self::cell_low(origin[0]), Self::cell_low(origin[2])];
        let high = [
            Self::cell_low(origin[0] + 15) + 1,
            Self::cell_low(origin[2] + 15) + 1,
        ];
        let (bx, bz) = (
            (origin[0] >> 2) + self.qx0_offset,
            (origin[2] >> 2) + self.qz0_offset,
        );
        let mut maximum = i32::MIN;
        for qz in (low[1].wrapping_shl(4) >> 2)..=((high[1].wrapping_shl(4) + 9) >> 2) {
            for qx in (low[0].wrapping_shl(4) >> 2)..=((high[0].wrapping_shl(4) + 9) >> 2) {
                let index = (qz - bz) * self.tqx + (qx - bx);
                maximum = maximum.max(table[index as usize]);
            }
        }
        let max_surface = maximum.wrapping_add(8);
        let skip_grid = max_surface.wrapping_add(12).div_euclid(12).wrapping_add(1);
        skip_grid.wrapping_mul(12).wrapping_add(11).wrapping_sub(1)
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Fluids {
    sea_level: i32,
    default_fluid: i32,
    lava: i32,
    air: i32,
    disabled: i32,
    classes: [i32; 3],
}

/// The aquifer kernels on an AMD GPU, beside a [`HipDensity`].
pub struct HipAquifer {
    module: Module,
}

/// Where an [`HipAquifer::sample_profiled`] call spent its time.
#[derive(Clone, Copy, Debug, Default)]
pub struct AquiferProfile {
    /// The terrain density over the volumes (its lattices and main stream).
    pub density: std::time::Duration,
    /// The barrier noise over the volumes.
    pub barrier: std::time::Duration,
    /// The surface tables, on the CPU, and their upload.
    pub surfaces: std::time::Duration,
    /// The cells' locations and their four noises.
    pub cells: std::time::Duration,
    /// The cells' fluid statuses.
    pub status: std::time::Duration,
    /// Every block's answer.
    pub blocks: std::time::Duration,
    /// Copying the density and the answers back.
    pub read: std::time::Duration,
}

/// A batch's terrain density and every block's aquifer answer, chunk after
/// chunk in the CPU's order, `(x + z * 16) * height + y`.
pub struct AquiferBatch {
    /// The terrain density itself, when asked for (a check); the fill needs only
    /// its sign, which each answer carries.
    pub density: Option<Vec<f32>>,
    /// A byte a block: bits 0-1 the state (0 none, the default block; 1 the
    /// default fluid; 2 lava; 3 air), bit 2 set when the block schedules a fluid
    /// update, bits 3-4 the density's sign (0 positive, 1 not, 2 NaN).
    pub answers: Vec<u8>,
}

impl HipAquifer {
    pub fn new(density: &HipDensity) -> Result<Self, GpuError> {
        let module = density.hip().load_module(HIP_AQUIFER)?;
        for name in ["aquifer_cells", "aquifer_status", "aquifer_blocks"] {
            module.function(name)?;
        }
        Ok(Self { module })
    }

    pub fn upload(
        &self,
        density: &HipDensity,
        programs: &AquiferPrograms,
        params: AquiferParams,
    ) -> Result<DeviceAquifer, GpuError> {
        let [a, b, c, d, e] = &programs.programs;
        Ok(DeviceAquifer {
            programs: [
                density.upload(a)?,
                density.upload(b)?,
                density.upload(c)?,
                density.upload(d)?,
                density.upload(e)?,
            ],
            params,
        })
    }

    /// The density and the aquifer's answers for chunk volumes of 16 by `height`
    /// by 16 at `origins` (chunk aligned), with `surfaces` giving the surface
    /// level at each column [`AquiferGrid::surface_columns`] lists.
    pub fn sample(
        &self,
        density: &HipDensity,
        final_density: &DeviceProgram,
        aquifer: &DeviceAquifer,
        origins: &[[i32; 3]],
        height: usize,
        with_density: bool,
        surfaces: impl FnMut(&[[i32; 2]]) -> Option<Vec<i32>>,
    ) -> Result<AquiferBatch, GpuError> {
        self.sample_profiled(
            density,
            final_density,
            aquifer,
            origins,
            height,
            with_density,
            surfaces,
            &mut AquiferProfile::default(),
        )
    }

    /// [`Self::sample`], adding where the time went to `time`.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_profiled(
        &self,
        density: &HipDensity,
        final_density: &DeviceProgram,
        aquifer: &DeviceAquifer,
        origins: &[[i32; 3]],
        height: usize,
        with_density: bool,
        mut surfaces: impl FnMut(&[[i32; 2]]) -> Option<Vec<i32>>,
        time: &mut AquiferProfile,
    ) -> Result<AquiferBatch, GpuError> {
        let mut clock = std::time::Instant::now();
        let mut lap = || {
            let now = std::time::Instant::now();
            let elapsed = now - clock;
            clock = now;
            elapsed
        };
        if origins.iter().any(|o| o[0] & 15 != 0 || o[2] & 15 != 0) {
            return Err(GpuError::new(
                "aquifer volumes must start at a chunk's corner",
            ));
        }
        if origins.windows(2).any(|w| w[0][1] != w[1][1]) {
            return Err(GpuError::new("aquifer volumes must share their bottom"));
        }
        let Some(first) = origins.first() else {
            return Ok(AquiferBatch {
                density: with_density.then(Vec::new),
                answers: Vec::new(),
            });
        };
        let hip = density.hip();
        let grid = AquiferGrid::new(first[1], height);
        let sizes = [16, height, 16];
        let mut profile = DensityProfile::default();
        let density_values =
            density.volumes_on_device(final_density, origins, sizes, &mut profile)?;
        time.density += lap();
        let [barrier, floodedness, spread, lava, exclusion] = &aquifer.programs;
        let barrier_values = density.volumes_on_device(barrier, origins, sizes, &mut profile)?;
        time.barrier += lap();
        // The surface tables and skip heights, on the CPU.
        let table_len = (grid.tqx * grid.tqz) as usize;
        let mut tables = Vec::with_capacity(table_len * origins.len());
        let mut skips = Vec::with_capacity(origins.len());
        for origin in origins {
            let levels = surfaces(&grid.surface_columns(*origin))
                .filter(|levels| levels.len() == table_len)
                .ok_or_else(|| GpuError::new("no surface levels"))?;
            skips.push(grid.skip_above_y(*origin, &levels));
            tables.extend(levels);
        }
        let chunks = origins.len();
        let cells = grid.cells() * chunks;
        let flat: Vec<i32> = origins.iter().flatten().copied().collect();
        let origins_buffer = hip.upload(&flat)?;
        let tables = hip.upload(&tables)?;
        let skips = hip.upload(&skips)?;
        time.surfaces += lap();
        let points = hip.alloc(12 * cells)?;
        let spread_points = hip.alloc(12 * cells)?;
        let lava_points = hip.alloc(12 * cells)?;
        let p = aquifer.params;
        let (mut random_lo, mut random_hi) = p.random;
        let mut chunks_arg = chunks as i32;
        let mut grid_arg = grid;
        {
            let mut args: [*mut c_void; 8] = [
                (&raw mut chunks_arg).cast(),
                ptr(&origins_buffer),
                (&raw mut grid_arg).cast(),
                (&raw mut random_lo).cast(),
                (&raw mut random_hi).cast(),
                ptr(&points),
                ptr(&spread_points),
                ptr(&lava_points),
            ];
            // SAFETY: the arguments match aquifer_cells; the buffers outlive the launch.
            unsafe {
                self.module
                    .function("aquifer_cells")?
                    .launch(cells, BLOCK, &mut args)?
            };
        }
        let floodedness_values = density.points_on_device(floodedness, &points, cells)?;
        let exclusion_values = density.points_on_device(exclusion, &points, cells)?;
        let spread_values = density.points_on_device(spread, &spread_points, cells)?;
        let lava_values = density.points_on_device(lava, &lava_points, cells)?;
        time.cells += lap();
        let class = |c: [bool; 3]| c[0] as i32 | (c[1] as i32) << 1 | (c[2] as i32) << 2;
        let mut fluids = Fluids {
            sea_level: p.sea_level,
            default_fluid: p.default_fluid as i32,
            lava: p.lava as i32,
            air: p.air as i32,
            disabled: p.disabled as i32,
            classes: p.classes.map(class),
        };
        let levels = hip.alloc(4 * cells)?;
        let states = hip.alloc(4 * cells)?;
        {
            let mut args: [*mut c_void; 12] = [
                (&raw mut chunks_arg).cast(),
                ptr(&origins_buffer),
                (&raw mut grid_arg).cast(),
                (&raw mut fluids).cast(),
                ptr(&tables),
                ptr(&points),
                ptr(&floodedness_values),
                ptr(&exclusion_values),
                ptr(&spread_values),
                ptr(&lava_values),
                ptr(&levels),
                ptr(&states),
            ];
            // SAFETY: the arguments match aquifer_status; the buffers outlive the launch.
            unsafe {
                self.module
                    .function("aquifer_status")?
                    .launch(cells, BLOCK, &mut args)?
            };
            time.status += lap();
        }
        let total = 256 * height * chunks;
        let out = hip.alloc(total)?;
        let mut height_arg = height as i32;
        {
            let mut args: [*mut c_void; 12] = [
                (&raw mut chunks_arg).cast(),
                ptr(&origins_buffer),
                (&raw mut height_arg).cast(),
                (&raw mut grid_arg).cast(),
                (&raw mut fluids).cast(),
                ptr(&skips),
                ptr(&density_values),
                ptr(&barrier_values),
                ptr(&points),
                ptr(&levels),
                ptr(&states),
                ptr(&out),
            ];
            // SAFETY: the arguments match aquifer_blocks; the buffers outlive the launch.
            unsafe {
                self.module
                    .function("aquifer_blocks")?
                    .launch(total, BLOCK, &mut args)?
            };
            time.blocks += lap();
        }
        let mut batch = AquiferBatch {
            density: with_density.then(|| vec![0.; total]),
            answers: vec![0; total],
        };
        if let Some(values) = &mut batch.density {
            density_values.read(values)?;
        }
        out.read(&mut batch.answers)?;
        time.read += lap();
        Ok(batch)
    }
}

/// A device buffer's pointer as a kernel argument: the argument array holds a
/// pointer to the pointer, which `Buffer` keeps at a stable address.
fn ptr(buffer: &crate::hip::Buffer) -> *mut c_void {
    buffer.arg()
}
