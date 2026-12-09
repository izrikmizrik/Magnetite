//! Stage 5b: a dimension's whole terrain density (`final_density`) on the GPU,
//! bit for bit with the CPU's `sample_volume` over chunk volumes.
//!
//! Needs the prepared game files (`.local/horizon-client/26.3`, or the
//! directory in `HORIZON_RESOURCES`) and a HIP device; skips (passes with a
//! note) without either.
use horizon_core::{
    density::{DensitySampler, SamplerContext},
    noise::DensityVolume,
};
use horizon_gpu::{
    density::{DensityProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::{path::PathBuf, sync::Arc, time::Instant};

fn resources() -> Option<PathBuf> {
    let path = std::env::var_os("HORIZON_RESOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3")
        });
    path.join("worldgen").is_dir().then_some(path)
}

fn hip_or_skip() -> Option<HipDensity> {
    let hip = Hip::open()
        .map_err(|e| eprintln!("skipped: no HIP device ({e})"))
        .ok()?;
    HipDensity::new(hip)
        .map_err(|e| eprintln!("skipped: HIP density unavailable ({e})"))
        .ok()
}

fn final_density(seed: i64, dimension: &str) -> Option<Arc<dyn DensitySampler>> {
    let Some(resources) = resources() else {
        eprintln!("skipped: no prepared game files");
        return None;
    };
    let registry = Box::leak(Box::new(
        horizon_world::level::data::load_registry(&resources).unwrap(),
    ));
    let data = GeneratorData::load(&resources.join("worldgen"), registry).unwrap();
    let generator =
        OverworldGenerator::for_dimension(data, seed, "minecraft:normal", dimension).unwrap();
    Some(generator.final_density())
}

/// Chunk origins spread over the world, near and far from spawn.
fn origins(count: usize, min_y: i32) -> Vec<[i32; 3]> {
    let mut state = 0x5eed_u64;
    (0..count)
        .map(|i| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let span = if i % 4 == 0 { 1_000_000 } else { 4_000 };
            let x = ((state >> 33) as i64 % span) as i32 & !15;
            let z = ((state >> 13) as i64 % span) as i32 & !15;
            [x, min_y, z]
        })
        .collect()
}

fn same(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn check(dimension: &str, min_y: i32, height: usize) {
    let Some(gpu) = hip_or_skip() else { return };
    for seed in [12345_i64, 0, -7045216784112301451] {
        let Some(sampler) = final_density(seed, dimension) else {
            return;
        };
        let program = match DensityProgram::compile(&sampler) {
            Ok(program) => program,
            Err(why) => panic!("{dimension} stays on the CPU: {why}"),
        };
        eprintln!(
            "{dimension} seed {seed}: {} instructions, {} slots, {} noise layers",
            program.instruction_count(),
            program.slot_count(),
            program.layer_count()
        );
        let device = gpu.upload(&program).unwrap();
        let sizes = [16, height, 16];
        let origins = origins(64, min_y);
        let started = Instant::now();
        let mut expected = Vec::with_capacity(origins.len() * 16 * height * 16);
        for origin in &origins {
            let volume = DensityVolume::new([16, height as i32, 16], *origin, [1, 1, 1]).unwrap();
            let mut buffer = vec![0.0_f32; volume.size()];
            sampler
                .sample_volume(&mut SamplerContext::cached(), &mut buffer, volume)
                .unwrap();
            expected.extend(buffer);
        }
        let cpu = started.elapsed();
        // Once to warm up (module load, first allocations), once timed.
        gpu.sample_volumes(&device, &origins, sizes).unwrap();
        let started = Instant::now();
        let actual = gpu.sample_volumes(&device, &origins, sizes).unwrap();
        let gpu_time = started.elapsed();
        let per_volume = 16 * height * 16;
        let mismatches: Vec<usize> = (0..expected.len())
            .filter(|&i| !same(expected[i], actual[i]))
            .collect();
        eprintln!(
            "{dimension} seed {seed}: {} chunks, CPU 1 thread {:.2} ms/chunk, GPU {:.3} ms/chunk, {} mismatches",
            origins.len(),
            cpu.as_secs_f64() * 1000.0 / origins.len() as f64,
            gpu_time.as_secs_f64() * 1000.0 / origins.len() as f64,
            mismatches.len()
        );
        if let Some(&first) = mismatches.first() {
            let (volume, local) = (first / per_volume, first % per_volume);
            let (y, column) = (local % height, local / height);
            panic!(
                "{dimension} seed {seed}: {} of {} values differ; first at chunk {:?} x {} y {} z {}: CPU {:?} ({:#x}) GPU {:?} ({:#x})",
                mismatches.len(),
                expected.len(),
                origins[volume],
                column % 16,
                y,
                column / 16,
                expected[first],
                expected[first].to_bits(),
                actual[first],
                actual[first].to_bits()
            );
        }
    }
}

#[test]
fn overworld_density_matches_cpu() {
    check("minecraft:overworld", -64, 384);
}

#[test]
fn nether_density_matches_cpu() {
    check("minecraft:the_nether", 0, 128);
}
