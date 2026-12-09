//! Where a batch of the GPU's density and aquifer spends its time: 256 chunks
//! in a row, as `/pregen` asks for them. A measurement, run on demand:
//! `cargo test -p horizon-gpu --test aquifer_profile -- --ignored --nocapture`.
use horizon_core::position::ChunkPos;
use horizon_gpu::{
    aquifer::{AquiferParams, AquiferProfile, AquiferPrograms, HipAquifer},
    density::{DensityProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::path::PathBuf;

#[test]
#[ignore = "a measurement"]
fn aquifer_batch_profile() {
    let resources =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3");
    let gpu = HipDensity::new(Hip::open().unwrap()).unwrap();
    let kernels = HipAquifer::new(&gpu).unwrap();
    let registry = Box::leak(Box::new(
        horizon_world::level::data::load_registry(&resources).unwrap(),
    ));
    let data = GeneratorData::load(&resources.join("worldgen"), registry).unwrap();
    let generator =
        OverworldGenerator::for_dimension(data, 12345, "minecraft:normal", "minecraft:overworld")
            .unwrap();
    let (min_y, height) = generator.noise_range();
    let height = height as usize;
    let final_density = gpu
        .upload(&DensityProgram::compile(&generator.final_density()).unwrap())
        .unwrap();
    let p = generator.aquifer_gpu_params().unwrap();
    let params = AquiferParams {
        random: p.random,
        sea_level: p.sea_level,
        default_fluid: p.default_fluid.0,
        lava: p.lava.0,
        air: p.air.0,
        disabled: p.disabled,
        classes: p.classes,
    };
    let programs = AquiferPrograms::compile(&generator.aquifer_samplers().unwrap()).unwrap();
    let device = kernels.upload(&gpu, &programs, params).unwrap();
    let surfaces = generator.aquifer_surfaces().unwrap();
    for round in 0..4 {
        // A fresh stretch each round, so the surface levels aren't all cached.
        let origins: Vec<[i32; 3]> = (0..2)
            .flat_map(|z| (0..128).map(move |x| ChunkPos::new(x - 64, z + round * 2)))
            .map(|c| [c.x * 16, min_y, c.z * 16])
            .collect();
        let mut time = AquiferProfile::default();
        let started = std::time::Instant::now();
        kernels
            .sample_profiled(
                &gpu,
                &final_density,
                &device,
                &origins,
                height,
                false,
                |c| surfaces.levels(c),
                &mut time,
            )
            .unwrap();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.;
        eprintln!(
            "{} chunks in {:.1} ms: density {:.1}, barrier {:.1}, surfaces {:.1}, cells {:.1}, status {:.1}, blocks {:.1}, read {:.1}",
            origins.len(),
            ms(started.elapsed()),
            ms(time.density),
            ms(time.barrier),
            ms(time.surfaces),
            ms(time.cells),
            ms(time.status),
            ms(time.blocks),
            ms(time.read),
        );
    }
}
