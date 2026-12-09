//! Aquifers sharing surface levels between chunks (`SurfaceCache`) give the
//! blocks each chunk's own levels give: the same chunks with sharing on and off.
//!
//! Needs the prepared game files (`.local/horizon-client/26.3`, or the
//! directory in `HORIZON_RESOURCES`); skips (passes with a note) without them.
use horizon_core::position::ChunkPos;
use horizon_world::worldgen::generator::{GeneratorData, OverworldGenerator};
use std::path::{Path, PathBuf};

fn resources() -> Option<PathBuf> {
    let path = std::env::var_os("HORIZON_RESOURCES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/horizon-client/26.3")
        });
    path.join("worldgen").is_dir().then_some(path)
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
fn shared_surface_levels_give_the_same_blocks() {
    let Some(resources) = resources() else {
        eprintln!("skipped: no prepared game files");
        return;
    };
    let seed = 12345_i64;
    let own = generator(&resources, seed);
    own.set_shared_surfaces(false);
    let shared = generator(&resources, seed);
    // Rows as /pregen walks them, near spawn and far out: oceans, mountains, caves.
    let chunks: Vec<ChunkPos> = (-4..4)
        .flat_map(|z| (-4..4).map(move |x| (x, z)))
        .chain((0..6).flat_map(|z| (0..6).map(move |x| (x + 30_000, z - 12_000))))
        .map(|(x, z)| ChunkPos::new(x, z))
        .collect();
    let (min, height) = own.level();
    let (mut a, mut b) = (own.worker(), shared.worker());
    for chunk in &chunks {
        let expected = a.generate_proto(*chunk).unwrap();
        let actual = b.generate_proto(*chunk).unwrap();
        for y in min..min + height {
            for z in 0..16 {
                for x in 0..16 {
                    let (wx, wz) = (chunk.x * 16 + x, chunk.z * 16 + z);
                    assert_eq!(
                        expected.block(wx, y, wz),
                        actual.block(wx, y, wz),
                        "chunk {chunk:?}: {} with its own levels, {} with shared ones at {wx} {y} {wz}",
                        expected.block_name(wx, y, wz),
                        actual.block_name(wx, y, wz),
                    );
                }
            }
        }
    }
    eprintln!("{} chunks the same", chunks.len());
}
