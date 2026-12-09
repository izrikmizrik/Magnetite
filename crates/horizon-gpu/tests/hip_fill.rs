//! Stage 6: chunks whose noise fill takes `final_density` from a GPU batch
//! (`OverworldGenerator::set_precomputed_density`) come out block for block as
//! the CPU generates them, after the surface and the carvers too.
//!
//! Needs the prepared game files (`.local/horizon-client/26.3`, or the
//! directory in `HORIZON_RESOURCES`) and a HIP device; skips (passes with a
//! note) without either.
use horizon_core::{noise::DensityVolume, position::ChunkPos};
use horizon_gpu::{
    density::{DensityProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator, PrecomputedDensity};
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

/// The GPU's densities by chunk, for one volume shape; counts what the fill took.
struct Batch {
    min_y: i32,
    height: usize,
    densities: Mutex<HashMap<ChunkPos, Vec<f32>>>,
    taken: AtomicUsize,
}

impl PrecomputedDensity for Batch {
    fn take(&self, chunk: ChunkPos, volume: DensityVolume) -> Option<Vec<f32>> {
        if volume.minimum()[1] != self.min_y || volume.sizes()[1] != self.height {
            return None;
        }
        let density = self.densities.lock().unwrap().remove(&chunk)?;
        self.taken.fetch_add(1, Ordering::Relaxed);
        Some(density)
    }
}

fn generator(resources: &Path, seed: i64, dimension: &str) -> OverworldGenerator {
    let registry = Box::leak(Box::new(
        horizon_world::level::data::load_registry(resources).unwrap(),
    ));
    let data = GeneratorData::load(&resources.join("worldgen"), registry).unwrap();
    OverworldGenerator::for_dimension(data, seed, "minecraft:normal", dimension).unwrap()
}

fn check(dimension: &str) {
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
    let seed = 12345_i64;
    let cpu = generator(&resources, seed, dimension);
    let with_gpu = generator(&resources, seed, dimension);
    let (min_y, height) = with_gpu.noise_range();
    let height = height as usize;
    let (level_min, level_height) = with_gpu.level();
    // A block of chunks near spawn and one far out: plains, oceans, mountains, caves.
    let chunks: Vec<ChunkPos> = (-3..3)
        .flat_map(|x| (-3..3).map(move |z| (x, z)))
        .chain((0..4).flat_map(|x| (0..4).map(move |z| (x + 30_000, z - 12_000))))
        .map(|(x, z)| ChunkPos::new(x, z))
        .collect();
    let origins: Vec<[i32; 3]> = chunks.iter().map(|c| [c.x * 16, min_y, c.z * 16]).collect();
    let program = DensityProgram::compile(&with_gpu.final_density()).unwrap();
    let device = gpu.upload(&program).unwrap();
    let values = gpu
        .sample_volumes(&device, &origins, [16, height, 16])
        .unwrap();
    let per_chunk = 16 * height * 16;
    let batch = Arc::new(Batch {
        min_y,
        height,
        densities: Mutex::new(
            chunks
                .iter()
                .zip(values.chunks_exact(per_chunk))
                .map(|(c, v)| (*c, v.to_vec()))
                .collect(),
        ),
        taken: AtomicUsize::new(0),
    });
    with_gpu.set_precomputed_density(batch.clone());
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
                        "{dimension} chunk {chunk:?}: {} on the CPU, {} with the GPU's density at {wx} {y} {wz}",
                        expected.block_name(wx, y, wz),
                        actual.block_name(wx, y, wz),
                    );
                }
            }
        }
    }
    let taken = batch.taken.load(Ordering::Relaxed);
    eprintln!(
        "{dimension}: {} chunks the same, {taken} of them filled from the GPU's density",
        chunks.len()
    );
    // Chunks with a beardifier or a blender keep the CPU's density; most have neither.
    assert!(
        taken * 2 > chunks.len(),
        "{dimension}: only {taken} of {} chunks took the GPU's density",
        chunks.len()
    );
}

#[test]
fn overworld_chunks_filled_from_gpu_density_match_cpu() {
    check("minecraft:overworld");
}

#[test]
fn nether_chunks_filled_from_gpu_density_match_cpu() {
    check("minecraft:the_nether");
}
