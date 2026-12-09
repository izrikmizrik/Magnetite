//! Stage 5c: chunks whose noise fill takes the terrain density and the noise
//! aquifer's answers from the GPU come out block for block as the CPU
//! generates them, and every answer the fill asks for is the CPU aquifer's
//! (`VERIFY_PRECOMPUTED_AQUIFER`).
//!
//! Needs the prepared game files (`.local/horizon-client/26.3`, or the
//! directory in `HORIZON_RESOURCES`) and a HIP device; skips (passes with a
//! note) without either.
use horizon_core::{noise::DensityVolume, position::ChunkPos};
use horizon_gpu::{
    aquifer::{AquiferParams, AquiferPrograms, HipAquifer},
    density::{DensityProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::terrain::density_signs;
use horizon_world::worldgen::{
    generator::{GeneratorData, OverworldGenerator, PrecomputedDensity},
    terrain::VERIFY_PRECOMPUTED_AQUIFER,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

fn resources() -> Option<PathBuf> {
    let path = std::env::var_os("HORIZON_RESOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3")
        });
    path.join("worldgen").is_dir().then_some(path)
}

type Terrain = (Vec<f32>, Vec<u8>);

/// The GPU's densities and aquifer answers by chunk; counts what the fill took.
struct Batch {
    min_y: i32,
    height: usize,
    chunks: Mutex<HashMap<ChunkPos, Terrain>>,
    taken: AtomicUsize,
}

impl PrecomputedDensity for Batch {
    fn take(&self, chunk: ChunkPos, volume: DensityVolume) -> Option<Vec<f32>> {
        self.take_terrain(chunk, volume).map(|(density, _)| density)
    }
    fn take_terrain(
        &self,
        chunk: ChunkPos,
        volume: DensityVolume,
    ) -> Option<(Vec<f32>, Option<Vec<u8>>)> {
        if volume.minimum()[1] != self.min_y || volume.sizes()[1] != self.height {
            return None;
        }
        let (density, substances) = self.chunks.lock().unwrap().remove(&chunk)?;
        self.taken.fetch_add(1, Ordering::Relaxed);
        Some((density, Some(substances)))
    }
}

fn generator(resources: &Path, seed: i64) -> OverworldGenerator {
    let registry = Box::leak(Box::new(
        horizon_world::level::data::load_registry(resources).unwrap(),
    ));
    let data = GeneratorData::load(&resources.join("worldgen"), registry).unwrap();
    OverworldGenerator::for_dimension(data, seed, "minecraft:normal", "minecraft:overworld")
        .unwrap()
}

#[test]
fn overworld_chunks_with_gpu_aquifer_match_cpu() {
    let Some(resources) = resources() else {
        eprintln!("skipped: no prepared game files");
        return;
    };
    let gpu = match Hip::open() {
        Ok(hip) => HipDensity::new(hip).unwrap(),
        Err(e) => {
            eprintln!("skipped: no HIP device ({e})");
            return;
        }
    };
    let aquifer_gpu = HipAquifer::new(&gpu).unwrap();
    VERIFY_PRECOMPUTED_AQUIFER.store(true, Ordering::Relaxed);
    let seed = 12345_i64;
    let cpu = generator(&resources, seed);
    let with_gpu = generator(&resources, seed);
    let (min_y, height) = with_gpu.noise_range();
    let height = height as usize;
    let (level_min, level_height) = with_gpu.level();
    // Near spawn and far out: plains, oceans, mountains, caves, lava lakes.
    let chunks: Vec<ChunkPos> = (-4..4)
        .flat_map(|z| (-4..4).map(move |x| (x, z)))
        .chain((0..5).flat_map(|z| (0..5).map(move |x| (x + 30_000, z - 12_000))))
        .chain((0..4).flat_map(|z| (0..4).map(move |x| (x - 7_000, z + 9_000))))
        .map(|(x, z)| ChunkPos::new(x, z))
        .collect();
    let origins: Vec<[i32; 3]> = chunks.iter().map(|c| [c.x * 16, min_y, c.z * 16]).collect();
    let final_density = gpu
        .upload(&DensityProgram::compile(&with_gpu.final_density()).unwrap())
        .unwrap();
    let programs = AquiferPrograms::compile(&with_gpu.aquifer_samplers().unwrap()).unwrap();
    let p = with_gpu
        .aquifer_gpu_params()
        .expect("a Xoroshiro noise aquifer");
    let params = AquiferParams {
        random: p.random,
        sea_level: p.sea_level,
        default_fluid: p.default_fluid.0,
        lava: p.lava.0,
        air: p.air.0,
        disabled: p.disabled,
        classes: p.classes,
    };
    let device = aquifer_gpu.upload(&gpu, &programs, params).unwrap();
    let surfaces = with_gpu.aquifer_surfaces().unwrap();
    let batch = aquifer_gpu
        .sample(
            &gpu,
            &final_density,
            &device,
            &origins,
            height,
            true,
            |columns| surfaces.levels(columns),
        )
        .unwrap();
    let per_chunk = 16 * height * 16;
    // The fill needs only the density's sign, which the answers carry.
    let signs = density_signs(&batch.answers);
    for (sign, value) in signs.iter().zip(batch.density.as_ref().unwrap()) {
        assert!(
            (*sign > 0.) == (*value > 0.) && sign.is_nan() == value.is_nan(),
            "{value} answered as {sign}"
        );
    }
    // First every answer against the CPU's, which needs the density itself
    // (`density + similarity * pressure`); then the blocks as `/pregen` fills
    // them, from the signs alone.
    let rounds = [(true, batch.density.as_ref().unwrap()), (false, &signs)];
    let mut taken = 0;
    for (verify, density) in rounds {
        VERIFY_PRECOMPUTED_AQUIFER.store(verify, Ordering::Relaxed);
        let with_gpu = generator(&resources, seed);
        let provider = Arc::new(Batch {
            min_y,
            height,
            chunks: Mutex::new(
                chunks
                    .iter()
                    .zip(density.chunks_exact(per_chunk))
                    .zip(batch.answers.chunks_exact(per_chunk))
                    .map(|((c, d), s)| (*c, (d.to_vec(), s.to_vec())))
                    .collect(),
            ),
            taken: AtomicUsize::new(0),
        });
        with_gpu.set_precomputed_density(provider.clone());
        let (mut a, mut b) = (cpu.worker(), with_gpu.worker());
        for chunk in &chunks {
            let expected = a.generate_proto(*chunk).unwrap();
            let actual = b.generate_proto(*chunk).unwrap();
            for y in level_min..level_min + level_height {
                for z in 0..16 {
                    for x in 0..16 {
                        let (wx, wz) = (chunk.x * 16 + x, chunk.z * 16 + z);
                        assert_eq!(
                            expected.block(wx, y, wz),
                            actual.block(wx, y, wz),
                            "chunk {chunk:?}: {} on the CPU, {} with the GPU's aquifer at {wx} {y} {wz} (verify {verify})",
                            expected.block_name(wx, y, wz),
                            actual.block_name(wx, y, wz),
                        );
                    }
                }
            }
        }
        taken = taken.max(provider.taken.load(Ordering::Relaxed));
    }
    VERIFY_PRECOMPUTED_AQUIFER.store(false, Ordering::Relaxed);
    eprintln!(
        "{} chunks the same, {taken} of them filled with the GPU's aquifer",
        chunks.len()
    );
    assert!(
        taken * 2 > chunks.len(),
        "only {taken} of {} chunks took the GPU's aquifer",
        chunks.len()
    );
}
