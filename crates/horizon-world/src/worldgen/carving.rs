//! Apply ordered carving-mask intervals to pre-lighting terrain.
use super::{
    material_condition::{
        CompiledSurfaceRule, MaterialConditions, MaterialDensitySources, MaterialRule,
        MaterialSurfaceQueries,
    },
    material_stage::{SurfaceError, TopMaterialInputs, top_material_cell},
    terrain::{TerrainAquifer, TerrainBlockStates, TerrainChunk, TerrainError},
};
use crate::{
    heightmap::HeightmapState,
    registry::{BlockRegistry, BlockStateId},
};
use horizon_core::{
    carving::CarvingMask, density::SamplerContext, noise::DensityVolume, position::BlockPos,
    random::RandomSource,
};
use std::collections::BTreeSet;

/// The block tag of blocks a carver treats as grass: carving one lets the carver restore the top
/// material (`Biome.getSurfaceBuilder`'s top block) on the subsoil it exposes below. Vanilla's
/// `grass_block` and `mycelium` always count; a mod adds its own (a peat grass block) here.
pub const CARVER_SURFACE_TAG: &str = "horizon:carver_surface";
/// The block tag of blocks a carver restores the top material on once the grass above them was
/// carved. Vanilla's `dirt` always counts; a mod adds its own (peat, silt) here.
pub const CARVER_SUBSOIL_TAG: &str = "horizon:carver_subsoil";
const VANILLA_SURFACE: [&str; 2] = ["minecraft:grass_block", "minecraft:mycelium"];
const VANILLA_SUBSOIL: &str = "minecraft:dirt";

/// Per-state predicates resolved once from the world's block registry and
/// `minecraft:uncarvable` tag. Keep these bound to the same registry as the chunk.
pub struct CarvingBlocks {
    flags: Vec<u8>,
}
impl CarvingBlocks {
    /// Vanilla's grass and subsoil only.
    pub fn from_registry(
        registry: &BlockRegistry,
        uncarvable: &BTreeSet<String>,
    ) -> Result<Self, TerrainError> {
        Self::from_registry_with_soil(registry, uncarvable, &BTreeSet::new(), &BTreeSet::new())
    }
    /// With the blocks of [`CARVER_SURFACE_TAG`] and [`CARVER_SUBSOIL_TAG`] added to vanilla's
    /// own (a name the registry lacks is ignored, as an optional tag entry is).
    pub fn from_registry_with_soil(
        registry: &BlockRegistry,
        uncarvable: &BTreeSet<String>,
        surface: &BTreeSet<String>,
        subsoil: &BTreeSet<String>,
    ) -> Result<Self, TerrainError> {
        for name in uncarvable
            .iter()
            .map(String::as_str)
            .chain(VANILLA_SURFACE)
            .chain([VANILLA_SUBSOIL])
        {
            if registry.default_state(name).is_none() {
                return Err(TerrainError::InvalidState);
            }
        }
        let flags = (0..registry.len())
            .map(|index| {
                let name = registry
                    .state(BlockStateId(index as u32))
                    .unwrap()
                    .name
                    .as_str();
                let grass = VANILLA_SURFACE.contains(&name) || surface.contains(name);
                let subsoil = name == VANILLA_SUBSOIL || subsoil.contains(name);
                u8::from(uncarvable.contains(name))
                    | (u8::from(grass) << 1)
                    | (u8::from(subsoil) << 2)
            })
            .collect();
        Ok(Self { flags })
    }
    fn flags(&self, state: BlockStateId) -> Result<u8, TerrainError> {
        self.flags
            .get(state.0 as usize)
            .copied()
            .ok_or(TerrainError::InvalidState)
    }
}

/// Visit mask runs in packed order and each interval top to bottom. The filter
/// receives local X/Z and absolute Y before any block or aquifer lookup. A run
/// remembers grass/mycelium even if its aquifer returns no replacement. Exposed
/// dirt below subsequent carved cells is restored through `top_material`.
/// Earlier writes, aquifer state and fluid postprocessing survive later errors.
pub fn apply_carving_mask<R: RandomSource, S: MaterialSurfaceQueries, B: TerrainBlockStates>(
    chunk: &mut TerrainChunk<'_, B>,
    mask: &CarvingMask,
    rule: MaterialRule,
    inputs: TopMaterialInputs<'_, R, S>,
    aquifer: &mut (impl TerrainAquifer + ?Sized),
    blocks: &CarvingBlocks,
    filter: impl FnMut([i32; 3]) -> bool,
) -> Result<(), SurfaceError>
where
    R::Positional: Clone,
{
    apply_carving_mask_shared(
        chunk, mask, &rule, &mut None, inputs, aquifer, blocks, filter,
    )
}
/// `apply_carving_mask` with the rule compiled once for the chunks `shared`
/// serves (`MaterialConditions::add_shared_rule`).
pub fn apply_carving_mask_shared<
    R: RandomSource,
    S: MaterialSurfaceQueries,
    B: TerrainBlockStates,
>(
    chunk: &mut TerrainChunk<'_, B>,
    mask: &CarvingMask,
    rule: &MaterialRule,
    shared: &mut Option<CompiledSurfaceRule<R>>,
    inputs: TopMaterialInputs<'_, R, S>,
    aquifer: &mut (impl TerrainAquifer + ?Sized),
    blocks: &CarvingBlocks,
    mut filter: impl FnMut([i32; 3]) -> bool,
) -> Result<(), SurfaceError>
where
    R::Positional: Clone,
{
    if mask.is_empty() {
        return Ok(());
    }
    // Restoring the dirt under a carved cell used to build a fresh material
    // worker, compile the whole surface rule and allocate its bindings for every
    // cell. One worker now serves the pass; only the 1x1x1 bindings move.
    let TopMaterialInputs {
        generation,
        root,
        surface,
        preliminary_surface,
        density_context,
    } = inputs;
    let volume =
        DensityVolume::new([1; 3], [0; 3], [1; 3]).map_err(|_| SurfaceError::InvalidVolume)?;
    let sources = MaterialDensitySources::new(
        surface,
        volume,
        preliminary_surface,
        SamplerContext::default(),
    )?;
    let mut worker =
        MaterialConditions::<R, _>::with_possible_biomes(generation, root, sources, None);
    let rule = worker.add_shared_rule(rule, shared)?;
    let cx = chunk.position().x.wrapping_shl(4);
    let cz = chunk.position().z.wrapping_shl(4);
    for column in mask.columns() {
        let mut found_surface = false;
        let x = cx.wrapping_add(column.x);
        let z = cz.wrapping_add(column.z);
        for y in (column.min_y..=column.max_y).rev() {
            if !filter([column.x, y, column.z]) {
                continue;
            }
            let flags = blocks.flags(chunk.block(x, y, z))?;
            if flags & 1 != 0 {
                continue;
            }
            found_surface |= flags & 2 != 0;
            let Some(state) = aquifer
                .compute_substance(density_context, [x, y, z], 0.)
                .map_err(TerrainError::from)?
            else {
                continue;
            };
            chunk.set_block_worldgen(x, y, z, state)?;
            if aquifer.should_schedule_fluid_update() && chunk.block_properties(state).has_fluid() {
                chunk.mark_postprocessing(x, y, z);
            }
            let below = y.wrapping_sub(1);
            if found_surface && blocks.flags(chunk.block(x, below, z))? & 4 != 0 {
                let submerged = chunk.block_properties(state).has_fluid();
                worker.retarget_surface_densities([x, below, z])?;
                let replacement = top_material_cell(
                    &mut worker,
                    chunk,
                    rule,
                    BlockPos::new(x, below, z),
                    submerged,
                )?;
                if let Some(replacement) = replacement {
                    chunk.set_block_worldgen(x, below, z, replacement)?;
                    if chunk.block_properties(replacement).has_fluid() {
                        chunk.mark_postprocessing(x, below, z);
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(names: &[&str]) -> BlockRegistry {
        let rows: Vec<serde_json::Value> = names
            .iter()
            .map(|name| {
                serde_json::json!([name, name.ends_with("air"), false, "",
                    {"id": name, "properties": {}}])
            })
            .collect();
        let defaults: serde_json::Map<String, serde_json::Value> = (names.iter().enumerate())
            .map(|(i, name)| ((*name).to_owned(), serde_json::json!(i)))
            .collect();
        let facts = serde_json::json!({"states": rows, "defaults": defaults});
        BlockRegistry::from_facts_json(facts.to_string().as_bytes()).unwrap()
    }

    const NAMES: [&str; 7] = [
        "minecraft:air",
        "minecraft:grass_block",
        "minecraft:mycelium",
        "minecraft:dirt",
        "minecraft:bedrock",
        "test:peat_grass_block",
        "test:peat",
    ];

    fn flags(blocks: &CarvingBlocks) -> Vec<u8> {
        (0..NAMES.len() as u32)
            .map(|i| blocks.flags(BlockStateId(i)).unwrap())
            .collect()
    }

    #[test]
    fn without_the_soil_tags_only_vanillas_grass_and_dirt_count() {
        let registry = registry(&NAMES);
        let uncarvable = BTreeSet::from(["minecraft:bedrock".to_owned()]);
        let plain = CarvingBlocks::from_registry(&registry, &uncarvable).unwrap();
        assert_eq!(flags(&plain), [0, 2, 2, 4, 1, 0, 0]);
        // Empty tags are vanilla's own answer, state for state.
        let empty = CarvingBlocks::from_registry_with_soil(
            &registry,
            &uncarvable,
            &BTreeSet::new(),
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(flags(&empty), flags(&plain));
    }

    #[test]
    fn a_mods_grass_and_subsoil_join_vanillas_through_the_tags() {
        let registry = registry(&NAMES);
        let blocks = CarvingBlocks::from_registry_with_soil(
            &registry,
            &BTreeSet::new(),
            &BTreeSet::from(["test:peat_grass_block".to_owned(), "test:absent".to_owned()]),
            &BTreeSet::from(["test:peat".to_owned()]),
        )
        .unwrap();
        assert_eq!(flags(&blocks), [0, 2, 2, 4, 0, 2, 4]);
    }
}
