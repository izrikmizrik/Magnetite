//! A dimension's `final_density` over chunk volumes: the CPU on 1..N threads
//! against the GPU in batches, the values checked equal (step 5d).
//!
//! density_bench <client resource dir> [--seed S] [--dimension D] [--chunks N] [--threads 1,8,16]
//!     [--batches 16,64,256]
use horizon_core::{
    density::{DensitySampler, SamplerContext},
    noise::DensityVolume,
};
use horizon_gpu::{
    density::{DensityProfile, DensityProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::{path::PathBuf, sync::Arc, time::Instant};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn list(text: &str) -> Result<Vec<usize>, Error> {
    Ok(text.split(',').map(str::parse).collect::<Result<_, _>>()?)
}

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let resources = PathBuf::from(args.next().ok_or("usage: density_bench <resources> ...")?);
    let (mut seed, mut dimension, mut chunks) =
        (12345_i64, "minecraft:overworld".to_string(), 1024);
    let (mut threads, mut batches) = (vec![1, 8, 16], vec![16, 64, 256]);
    while let Some(arg) = args.next() {
        let value = args.next().ok_or(format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--seed" => seed = value.parse()?,
            "--dimension" => dimension = value,
            "--chunks" => chunks = value.parse()?,
            "--threads" => threads = list(&value)?,
            "--batches" => batches = list(&value)?,
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let registry = Box::leak(Box::new(horizon_world::level::data::load_registry(
        &resources,
    )?));
    let data = GeneratorData::load(&resources.join("worldgen"), registry)?;
    let generator = OverworldGenerator::for_dimension(data, seed, "minecraft:normal", &dimension)?;
    let sampler = generator.final_density();
    let (min_y, height) = match dimension.as_str() {
        "minecraft:the_nether" => (0, 128),
        "minecraft:the_end" => (0, 128),
        _ => (-64, 384),
    };
    // A square of chunks around spawn, as /pregen walks them.
    let side = (chunks as f64).sqrt().ceil() as i32;
    let origins: Vec<[i32; 3]> = (0..chunks as i32)
        .map(|i| {
            [
                (i % side - side / 2) * 16,
                min_y,
                (i / side - side / 2) * 16,
            ]
        })
        .collect();
    let per_volume = 16 * height * 16;

    let mut reference = Vec::new();
    for &count in &threads {
        let started = Instant::now();
        let values = cpu(&sampler, &origins, height, count);
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "CPU {count:2} threads: {:8.1} chunks/s ({:.3} ms/chunk)",
            chunks as f64 / seconds,
            seconds * 1000.0 / chunks as f64
        );
        if reference.is_empty() {
            reference = values;
        }
    }

    let hip = match Hip::open() {
        Ok(hip) => hip,
        Err(error) => {
            println!("no HIP device: {error}");
            return Ok(());
        }
    };
    println!("GPU {}", hip.name());
    let gpu = HipDensity::new(hip)?;
    let program = DensityProgram::compile(&sampler).map_err(|e| e.to_string())?;
    println!(
        "program: {} instructions ({} per block), {} lattices, {} registers, {} noise layers",
        program.instruction_count(),
        program.main_instruction_count(),
        program.slot_count(),
        program.register_count(),
        program.layer_count()
    );
    let device = gpu.upload(&program)?;
    gpu.sample_volumes(
        &device,
        &origins[..batches[0].min(chunks)],
        [16, height, 16],
    )?;
    for &batch in &batches {
        let mut profile = DensityProfile::default();
        let started = Instant::now();
        let mut values = Vec::with_capacity(reference.len());
        for part in origins.chunks(batch) {
            values.extend(gpu.sample_volumes_profiled(
                &device,
                part,
                [16, height, 16],
                &mut profile,
            )?);
        }
        let seconds = started.elapsed().as_secs_f64();
        let differ = reference
            .iter()
            .zip(&values)
            .filter(|(a, b)| a.to_bits() != b.to_bits() && !(a.is_nan() && b.is_nan()))
            .count();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / chunks as f64;
        println!(
            "GPU batch {batch:4}: {:8.1} chunks/s ({:.3} ms/chunk: lattices {:.3}, blocks {:.3}, read {:.3}, copy {:.3}), {differ} of {} values differ",
            chunks as f64 / seconds,
            seconds * 1000.0 / chunks as f64,
            ms(profile.lattices),
            ms(profile.main),
            ms(profile.read),
            ms(profile.copy),
            chunks * per_volume
        );
    }
    Ok(())
}

/// The volumes on `threads` threads, each with its own context reset between
/// chunks as a generation worker does, the values in origin order.
fn cpu(
    sampler: &Arc<dyn DensitySampler>,
    origins: &[[i32; 3]],
    height: usize,
    threads: usize,
) -> Vec<f32> {
    let per_volume = 16 * height * 16;
    let mut values = vec![0.0_f32; origins.len() * per_volume];
    let per_thread = origins.len().div_ceil(threads);
    std::thread::scope(|scope| {
        for (origins, values) in origins
            .chunks(per_thread)
            .zip(values.chunks_mut(per_thread * per_volume))
        {
            scope.spawn(move || {
                let mut context = SamplerContext::cached();
                for (origin, buffer) in origins.iter().zip(values.chunks_mut(per_volume)) {
                    context.reset();
                    let volume =
                        DensityVolume::new([16, height as i32, 16], *origin, [1, 1, 1]).unwrap();
                    sampler.sample_volume(&mut context, buffer, volume).unwrap();
                }
            });
        }
    });
    values
}
