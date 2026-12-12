//! Worker adapters for mods' feature, placement modifier and block state provider types (native
//! and wasm alike): the mods' `FeatureType`s, `PlacementModifierType`s and
//! `BlockStateProviderType`s as the engine's, handed over before any world opens.
use super::native_structure_types::engine_heightmap;
use super::native_worldgen::WorkerResources;
use horizon_world::worldgen::mod_features::{
    ModFeature, ModFeatureDecoded, ModFeatureType, ModFeatureTypes, ModNeeds, ModPlacement,
    ModPlacementDecoded, ModPlacementType, ModPlacementTypes, ModStateProvider,
    ModStateProviderDecoded, ModStateProviderType, ModStateProviderTypes, ModWorldgenTarget,
    install_mod_feature_types, install_mod_placement_types, install_mod_state_provider_types,
};
use mod_api::{
    BlockKey, BlockMetadata, BlockState, BlockStateProviderType, FeatureContext, FeatureType,
    HeightmapType, PlacementModifierType, StructureRandom,
};
use std::sync::Arc;

struct FeatureTypeAdapter {
    mod_id: &'static str,
    ty: Arc<dyn FeatureType>,
}
impl ModFeatureType for FeatureTypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<ModFeatureDecoded, String> {
        let decoded = self.ty.decode(json)?;
        Ok(ModFeatureDecoded {
            feature: Arc::new(FeatureAdapter(decoded.feature)),
            needs: ModNeeds {
                placed_features: decoded.placed_features,
                biome_sets: decoded.biome_sets,
            },
        })
    }
}

struct FeatureAdapter(Arc<dyn mod_api::Feature>);
impl ModFeature for FeatureAdapter {
    fn place(
        &self,
        target: &mut dyn ModWorldgenTarget,
        origin: [i32; 3],
    ) -> Result<bool, String> {
        self.0.place(&mut Context::new(target)?, origin)
    }
}

struct PlacementTypeAdapter {
    mod_id: &'static str,
    ty: Arc<dyn PlacementModifierType>,
}
impl ModPlacementType for PlacementTypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<ModPlacementDecoded, String> {
        let decoded = self.ty.decode(json)?;
        Ok(ModPlacementDecoded {
            modifier: Arc::new(PlacementAdapter(decoded.modifier)),
            needs: ModNeeds {
                placed_features: Vec::new(),
                biome_sets: decoded.biome_sets,
            },
        })
    }
}

struct PlacementAdapter(Arc<dyn mod_api::PlacementModifier>);
impl ModPlacement for PlacementAdapter {
    fn modify(
        &self,
        target: &mut dyn ModWorldgenTarget,
        position: [i32; 3],
    ) -> Result<Vec<[i32; 3]>, String> {
        self.0.modify(&mut Context::new(target)?, position)
    }
}

struct StateProviderTypeAdapter {
    mod_id: &'static str,
    ty: Arc<dyn BlockStateProviderType>,
}
impl ModStateProviderType for StateProviderTypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<ModStateProviderDecoded, String> {
        let decoded = self.ty.decode(json)?;
        Ok(ModStateProviderDecoded {
            provider: Arc::new(StateProviderAdapter(decoded.provider)),
            needs: ModNeeds {
                placed_features: Vec::new(),
                biome_sets: decoded.biome_sets,
            },
        })
    }
}

struct StateProviderAdapter(Arc<dyn mod_api::BlockStateProvider>);
impl ModStateProvider for StateProviderAdapter {
    fn state(
        &self,
        target: &mut dyn ModWorldgenTarget,
        position: [i32; 3],
    ) -> Result<Option<horizon_world::registry::BlockStateId>, String> {
        let mut context = Context::new(target)?;
        let Some(state) = self.0.state(&mut context, position)? else {
            return Ok(None);
        };
        (context.worker.index.to_engine(state))
            .map(Some)
            .map_err(|_| "a block state the world does not have".to_owned())
    }
}

/// The engine's target of one call, as a [`FeatureContext`] and its random: a feature's or
/// modifier's, or a tree part's (`native_tree_parts`).
pub(super) struct Context<'a, T: ?Sized + ModWorldgenTarget = dyn ModWorldgenTarget> {
    pub(super) target: &'a mut T,
    pub(super) worker: WorkerResources,
}
impl<'a, T: ?Sized + ModWorldgenTarget> Context<'a, T> {
    pub(super) fn new(target: &'a mut T) -> Result<Self, String> {
        let worker = target
            .registry()
            .and_then(|registry| WorkerResources::get(registry).ok())
            .ok_or("the world's block states are unavailable to mods")?
            .clone();
        Ok(Self { target, worker })
    }
}

impl<T: ?Sized + ModWorldgenTarget> StructureRandom for Context<'_, T> {
    fn next_int_bound(&mut self, bound: i32) -> i32 {
        self.target.next_int(bound).unwrap_or(0)
    }
    fn next_long(&mut self) -> i64 {
        self.target.next_long()
    }
    fn next_float(&mut self) -> f32 {
        self.target.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.target.next_double()
    }
    fn next_boolean(&mut self) -> bool {
        self.target.next_boolean()
    }
}

impl<T: ?Sized + ModWorldgenTarget> FeatureContext for Context<'_, T> {
    fn metadata(&self) -> &dyn BlockMetadata {
        self.worker.metadata
    }
    fn random(&mut self) -> &mut dyn StructureRandom {
        self
    }
    fn state(&self, block: BlockKey) -> BlockState {
        self.worker.state(block)
    }
    fn state_with(&self, block: BlockKey, properties: &[(&str, &str)]) -> BlockState {
        match self.target.registry() {
            Some(registry) => self.worker.state_with(registry, block, properties),
            None => self.worker.state(block),
        }
    }
    fn is_air(&self, state: BlockState) -> bool {
        self.worker.is_air(state)
    }
    fn block(&mut self, pos: [i32; 3]) -> Option<BlockState> {
        let state = self.target.block(pos)?;
        self.worker.index.to_api(state).ok()
    }
    fn set_block(&mut self, pos: [i32; 3], state: BlockState, flags: i32) -> bool {
        let Ok(state) = self.worker.index.to_engine(state) else {
            return false;
        };
        self.target.set_block(pos, state, flags)
    }
    fn block_in_tag(&mut self, pos: [i32; 3], tag: &str) -> bool {
        self.target.block_matches_tag(pos, tag.strip_prefix('#').unwrap_or(tag))
    }
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32> {
        self.target.height(engine_heightmap(kind), x, z)
    }
    fn min_y(&mut self) -> Option<i32> {
        self.target.min_y()
    }
    fn max_y(&mut self) -> Option<i32> {
        self.target.max_y()
    }
    fn sea_level(&mut self) -> Option<i32> {
        self.target.sea_level()
    }
    fn seed(&mut self) -> Option<i64> {
        self.target.seed()
    }
    fn biome_in(&mut self, set: u32, pos: [i32; 3]) -> bool {
        self.target.biome_in(set as usize, pos)
    }
    fn noise(&mut self, id: &str, x: f64, y: f64, z: f64) -> Option<f64> {
        self.target.sample_noise(id, [x, y, z])
    }
    fn noise_router(&mut self, field: &str, pos: [i32; 3]) -> Option<f64> {
        self.target.sample_router(field, pos)
    }
    fn in_structure(&mut self, pos: [i32; 3], search_range: u32, structures: &[&str]) -> bool {
        let range = i32::try_from(search_range.min(64)).unwrap_or(64);
        self.target.structure_near(pos, range, structures)
    }
    fn place_feature(&mut self, index: u32, pos: [i32; 3]) -> Result<bool, String> {
        self.target.place_feature(index as usize, pos)
    }
    fn charge(&mut self, units: u32) -> bool {
        self.target.charge(units)
    }
}

fn installed_feature_types() -> ModFeatureTypes {
    mod_api::__private::feature_type_declarations()
        .into_iter()
        .map(|(id, mod_id, ty)| {
            let adapter = FeatureTypeAdapter { mod_id, ty };
            (id.to_owned(), Arc::new(adapter) as Arc<dyn ModFeatureType>)
        })
        .collect()
}

fn installed_placement_types() -> ModPlacementTypes {
    mod_api::__private::placement_modifier_type_declarations()
        .into_iter()
        .map(|(id, mod_id, ty)| {
            let adapter = PlacementTypeAdapter { mod_id, ty };
            (id.to_owned(), Arc::new(adapter) as Arc<dyn ModPlacementType>)
        })
        .collect()
}

fn installed_state_provider_types() -> ModStateProviderTypes {
    mod_api::__private::block_state_provider_type_declarations()
        .into_iter()
        .map(|(id, mod_id, ty)| {
            let adapter = StateProviderTypeAdapter { mod_id, ty };
            (id.to_owned(), Arc::new(adapter) as Arc<dyn ModStateProviderType>)
        })
        .collect()
}

/// Hand the feature, placement modifier and block state provider types the mods registered to
/// the engine, before any world opens.
pub(in crate::game) fn install() {
    if install_mod_state_provider_types(installed_state_provider_types()).is_err() {
        log::warn!("Mod block state provider types already installed; keeping the first table");
    }
    if install_mod_feature_types(installed_feature_types()).is_err() {
        log::warn!("Mod feature types already installed; keeping the first table");
    }
    if install_mod_placement_types(installed_placement_types()).is_err() {
        log::warn!("Mod placement modifier types already installed; keeping the first table");
    }
}
