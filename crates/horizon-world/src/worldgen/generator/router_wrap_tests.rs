//! Noise router wrappers from the worldgen modifiers reach the level's generator: a wrapper
//! around the overworld's final density changes its chunks, leaves other levels alone, and one
//! naming a density function the data lacks fails the level.
use super::super::{noise_router_wrap::WRAP_NOISE_ROUTER, overrides::WorldgenOverrides};
use super::*;

fn resources() -> Option<std::path::PathBuf> {
    let root = std::env::var_os("HORIZON_TEST_RESOURCES")
        .or_else(|| std::env::var_os("HORIZON_RESOURCES"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3")
        });
    if root.join("worldgen/world_presets.json").exists() {
        Some(root)
    } else {
        eprintln!("skipping: no worldgen bundle at {}", root.display());
        None
    }
}

fn data(root: &Path, wrapper: Option<Value>) -> Arc<GeneratorData> {
    let registry = Box::leak(Box::new(
        crate::level::data::load_registry(root).expect("registry"),
    ));
    let mut overrides = WorldgenOverrides::default();
    if let Some(function) = wrapper {
        overrides.set(
            crate::worldgen::surface_rule_injection::WORLDGEN_MODIFIERS,
            "test:sky",
            serde_json::json!({"type": WRAP_NOISE_ROUTER, "levels": ["minecraft:overworld"],
                "target": "final_density", "wrapper_function": function})
            .to_string(),
        );
    }
    GeneratorData::load_with(&root.join("worldgen"), registry, &overrides).expect("worldgen data")
}

/// Per column of chunk 0, 0's diagonal, how many of its blocks are stone or deepslate: terrain
/// the final density makes, not the bedrock, water or lava other stages add.
fn tops(data: Arc<GeneratorData>, dimension: &str) -> Vec<usize> {
    let generator = OverworldGenerator::for_world(data, 4321, "minecraft:normal", dimension, false)
        .expect("generator");
    let chunk = generator
        .worker()
        .generate_proto(ChunkPos::new(0, 0))
        .unwrap();
    (0..16)
        .map(|x| {
            (-64..320)
                .filter(|&y| {
                    matches!(
                        chunk.block_name(x, y, x),
                        "minecraft:stone" | "minecraft:deepslate" | "minecraft:netherrack"
                    )
                })
                .count()
        })
        .collect()
}

#[test]
fn a_wrapper_reaches_its_level_only() {
    let Some(root) = resources() else { return };
    let vanilla = data(&root, None);
    let air = data(
        &root,
        Some(serde_json::json!({"type": "minecraft:min",
            "left": {"type": "horizon:wrapped_marker"}, "right": -1.0})),
    );
    // min(final density, -1) is never solid: of a column's hundred stone blocks only the few
    // aquifer barriers (the default block, whatever the density) are left.
    let vanilla_tops = tops(vanilla.clone(), "minecraft:overworld");
    let air_tops = tops(air.clone(), "minecraft:overworld");
    assert!(vanilla_tops.iter().all(|&n| n > 50), "{vanilla_tops:?}");
    assert!(air_tops.iter().all(|&n| n < 10), "{air_tops:?}");
    assert_eq!(
        tops(air, "minecraft:the_nether"),
        tops(vanilla, "minecraft:the_nether")
    );
    let unknown = data(&root, Some(serde_json::json!("test:nope")));
    assert!(
        OverworldGenerator::for_world(
            unknown,
            4321,
            "minecraft:normal",
            "minecraft:overworld",
            false
        )
        .is_err()
    );
}
