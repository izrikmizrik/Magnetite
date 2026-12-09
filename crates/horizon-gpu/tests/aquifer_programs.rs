//! Which of the aquifer's six samplers the GPU compiler takes (stage 5c).
use horizon_gpu::density::DensityProgram;
use horizon_world::worldgen::{
    aquifer::AquiferField,
    generator::{GeneratorData, OverworldGenerator},
};
use std::path::PathBuf;

#[test]
fn aquifer_samplers_compile() {
    let resources =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3");
    if !resources.join("worldgen").is_dir() {
        eprintln!("skipped: no prepared game files");
        return;
    }
    let registry = Box::leak(Box::new(
        horizon_world::level::data::load_registry(&resources).unwrap(),
    ));
    let data = GeneratorData::load(&resources.join("worldgen"), registry).unwrap();
    let generator =
        OverworldGenerator::for_dimension(data, 12345, "minecraft:normal", "minecraft:overworld")
            .unwrap();
    let samplers = generator
        .aquifer_samplers()
        .expect("overworld has a noise aquifer");
    for (field, sampler) in AquiferField::ALL.iter().zip(&samplers) {
        let program = DensityProgram::compile(sampler);
        match &program {
            Ok(p) => eprintln!(
                "{}: {} instructions, {} slots, {} layers",
                field.name(),
                p.instruction_count(),
                p.slot_count(),
                p.layer_count()
            ),
            Err(e) => eprintln!("{}: unsupported: {}", field.name(), e.0),
        }
        // `surface_level` searches down for the top surface (FindTopSurface), which the
        // compiler doesn't take yet; the other five are plain noise graphs.
        assert_eq!(
            program.is_ok(),
            *field != AquiferField::SurfaceLevel,
            "{}",
            field.name()
        );
    }
}
