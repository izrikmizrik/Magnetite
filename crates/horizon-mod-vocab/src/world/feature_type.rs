//! Feature types and placement modifier types a mod registers: a `{"type": "modid:boulder", ...}`
//! configured feature, or a `{"type": "modid:noise_slope", ...}` entry of a placed feature's
//! `placement`, that any feature JSON (a data pack's, a biome's, another feature's nested one)
//! can name next to vanilla's, as
//! [`register_feature_type`](crate::Registrar::register_feature_type) and
//! [`register_placement_modifier_type`](crate::Registrar::register_placement_modifier_type)
//! hand them over once at startup (NeoForge's registries `FEATURE` and `PLACEMENT_MODIFIER_TYPE`).
//! A decoded one is a node of the game's own feature graph: biome decoration, nested features,
//! `/place feature` and growth run it where they would run a vanilla one, with the caller's
//! random and work budget.
//!
//! There is no `Host` here: features place on the worldgen worker threads, neighbouring chunks
//! at once, so a type and what it decodes keep no mutable state and see only the
//! [`FeatureContext`] of one call. A wasm mod's calls run one at a time for its mod's group.
use crate::{BlockKey, BlockMetadata, BlockState, HeightmapType, StructureRandom};
use crate::wire::{Reader, Wire, WireError, Writer};
use std::sync::Arc;

crate::wire::wire_handlers::handler!(dyn FeatureType, "FeatureType");
crate::wire::wire_handlers::handler!(dyn Feature, "Feature");
crate::wire::wire_handlers::handler!(dyn PlacementModifierType, "PlacementModifierType");
crate::wire::wire_handlers::handler!(dyn PlacementModifier, "PlacementModifier");
crate::wire::wire_handlers::handler!(dyn BlockStateProviderType, "BlockStateProviderType");
crate::wire::wire_handlers::handler!(dyn BlockStateProvider, "BlockStateProvider");

/// What a [`FeatureType`] decodes: the feature, and what the game resolves for it once, at
/// load.
// exhaustive: mods build it themselves as decode's answer
#[derive(horizon_mod_api_macros::Wire)]
pub struct DecodedFeature {
    /// The feature, shared with the game, which keeps it in the decoded feature graph.
    pub feature: Arc<dyn Feature>,
    /// Placed features the feature places through
    /// [`FeatureContext::place_feature`], by index in this list: each a placed feature's id
    /// (`"minecraft:trees_plains"`, resolved through the data packs) or a whole inline placed
    /// feature object (`{"feature": ..., "placement": [...]}`) as JSON text. An unknown id refuses
    /// the feature JSON. At most 1024.
    pub placed_features: Vec<String>,
    /// Biome sets the feature tests through [`FeatureContext::biome_in`], by index in this list:
    /// each a holder set as JSON text (`"\"#minecraft:is_forest\""`, `"\"minecraft:plains\""`,
    /// `"[\"a:b\", \"c:d\"]"`). At most 1024.
    pub biome_sets: Vec<String>,
}

impl DecodedFeature {
    /// A feature that needs nothing resolved.
    pub fn new(feature: Arc<dyn Feature>) -> Self {
        Self {
            feature,
            placed_features: Vec::new(),
            biome_sets: Vec::new(),
        }
    }
}

/// A mod's feature type: vanilla's `Feature` with its codec. Implemented once, kept by the game.
pub trait FeatureType: Send + Sync + 'static {
    /// The whole configured feature object (its `type` field included) as JSON text, asked each
    /// time worldgen data loads (and once more by the data packs' feature catalog for its
    /// [`placed_features`](DecodedFeature::placed_features)). An `Err` refuses the feature JSON
    /// that names it, with the type's id and the message. Resolve block states here or once in
    /// the first [`Feature::place`], never once per placed block.
    fn decode(&self, json: &str) -> Result<DecodedFeature, String>;
}

/// One decoded feature: vanilla's `Feature.place`. It must be a pure function of its config,
/// the context's random and the blocks it reads: the same seed gives the same world on every
/// thread and machine.
pub trait Feature: Send + Sync + 'static {
    /// Place at `origin`. `Ok(true)` when it placed something, `Ok(false)` when it did not (its
    /// writes stay, as in vanilla). An `Err` ends the whole decoration run of this feature (the
    /// game logs it with the type's id) and is meant for a broken config, never an ordinary miss.
    fn place(&self, context: &mut dyn FeatureContext, origin: [i32; 3]) -> Result<bool, String>;
}

/// What a [`PlacementModifierType`] decodes.
// exhaustive: mods build it themselves as decode's answer
#[derive(horizon_mod_api_macros::Wire)]
pub struct DecodedPlacementModifier {
    /// The modifier, shared with the game.
    pub modifier: Arc<dyn PlacementModifier>,
    /// Biome sets the modifier tests through [`FeatureContext::biome_in`], as in
    /// [`DecodedFeature::biome_sets`].
    pub biome_sets: Vec<String>,
}

impl DecodedPlacementModifier {
    /// A modifier that needs nothing resolved.
    pub fn new(modifier: Arc<dyn PlacementModifier>) -> Self {
        Self {
            modifier,
            biome_sets: Vec::new(),
        }
    }
}

/// A mod's placement modifier type: vanilla's `PlacementModifierType` with its codec.
pub trait PlacementModifierType: Send + Sync + 'static {
    /// The whole modifier object (its `type` field included) as JSON text, asked each time
    /// worldgen data loads. An `Err` refuses the placed feature that names it.
    fn decode(&self, json: &str) -> Result<DecodedPlacementModifier, String>;
}

/// One decoded placement modifier: vanilla's `PlacementModifier.modify` for one input
/// position.
pub trait PlacementModifier: Send + Sync + 'static {
    /// The output positions for `position`, in order; duplicates are kept and each runs the
    /// rest of the chain (depth first, as vanilla's `FeaturePlacer` does). Draw only from the
    /// context's random. The context's writes are refused here
    /// ([`set_block`](FeatureContext::set_block) answers `false`), and so are nested features.
    /// At most 65,536 positions. An `Err` ends the placement as a feature's does.
    fn modify(
        &self,
        context: &mut dyn FeatureContext,
        position: [i32; 3],
    ) -> Result<Vec<[i32; 3]>, String>;
}

/// What a [`BlockStateProviderType`] decodes.
// exhaustive: mods build it themselves as decode's answer
#[derive(horizon_mod_api_macros::Wire)]
pub struct DecodedBlockStateProvider {
    /// The provider, shared with the game.
    pub provider: Arc<dyn BlockStateProvider>,
    /// Biome sets the provider tests through [`FeatureContext::biome_in`], as in
    /// [`DecodedFeature::biome_sets`].
    pub biome_sets: Vec<String>,
}

impl DecodedBlockStateProvider {
    /// A provider that needs nothing resolved.
    pub fn new(provider: Arc<dyn BlockStateProvider>) -> Self {
        Self {
            provider,
            biome_sets: Vec::new(),
        }
    }
}

/// A mod's block state provider type: vanilla's `BlockStateProviderType` with its codec, for
/// the providers features name (`state_provider`, `trunk_provider`, a vegetation patch's
/// `ground_state`, ...).
pub trait BlockStateProviderType: Send + Sync + 'static {
    /// The whole provider object (its `type` field included) as JSON text, asked each time
    /// worldgen data loads. An `Err` refuses the feature that names it.
    fn decode(&self, json: &str) -> Result<DecodedBlockStateProvider, String>;
}

/// One decoded block state provider: vanilla's `BlockStateProvider.getOptionalState`.
pub trait BlockStateProvider: Send + Sync + 'static {
    /// The state for `position`, or `None` where it gives none (vanilla's `getState` then keeps
    /// the block there). Draw only from the context's random, which is the calling feature's.
    /// Writes and nested features are refused here, as in a placement modifier. An `Err` ends
    /// the calling feature's run.
    fn state(
        &self,
        context: &mut dyn FeatureContext,
        position: [i32; 3],
    ) -> Result<Option<BlockState>, String>;
}

/// The world one feature or modifier call sees: vanilla's `WorldGenLevel` around the chunk
/// being decorated (3 × 3 chunks readable, the decorated chunk and its neighbours' edges
/// writable, as `WorldGenRegion` allows), or the live level for growth and commands. A read
/// outside it answers `None` (or `false`); a write outside it answers `false` and loads nothing.
pub trait FeatureContext {
    /// Immutable block metadata for this worker's resource snapshot.
    fn metadata(&self) -> &dyn BlockMetadata;
    /// The caller's random (decoration's feature-seeded `WorldgenRandom`, a sapling's or a
    /// command's), shared with the chain's modifiers and nested features in call order.
    fn random(&mut self) -> &mut dyn StructureRandom;
    /// The block's default state.
    fn state(&self, block: BlockKey) -> BlockState;
    /// A block state with partial properties; missing properties keep defaults.
    fn state_with(&self, block: BlockKey, properties: &[(&str, &str)]) -> BlockState;
    /// `BlockState.isAir`.
    fn is_air(&self, state: BlockState) -> bool;
    /// The block at `pos`, or `None` outside the readable region.
    fn block(&mut self, pos: [i32; 3]) -> Option<BlockState>;
    /// `WorldGenLevel.setBlock(pos, state, flags)` (vanilla's features pass 2, or 3 to also
    /// update neighbours): whether it was written. Each write spends one unit of the run's work
    /// budget.
    fn set_block(&mut self, pos: [i32; 3], state: BlockState, flags: i32) -> bool;
    /// Whether the block at `pos` is in block tag `tag` (`"minecraft:logs"`, no `#`).
    fn block_in_tag(&mut self, pos: [i32; 3], tag: &str) -> bool;
    /// `WorldGenLevel.getHeight` of the heightmap kind at (x, z).
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32>;
    /// The level's minimum block Y.
    fn min_y(&mut self) -> Option<i32>;
    /// The level's maximum block Y.
    fn max_y(&mut self) -> Option<i32>;
    /// The level's sea level.
    fn sea_level(&mut self) -> Option<i32>;
    /// The world's seed.
    fn seed(&mut self) -> Option<i64>;
    /// Whether the biome at `pos` is in the decoded biome set `set`
    /// ([`DecodedFeature::biome_sets`]); `false` for an unknown index.
    fn biome_in(&mut self, set: u32, pos: [i32; 3]) -> bool;
    /// The world's noise `id` (a `worldgen/noise` entry such as `"minecraft:temperature"`,
    /// seeded as vanilla's `RandomState.getOrCreateNoise` seeds it) at `(x, y, z)`: what
    /// Lithostitched's `noise_slope` reads. `None` for an unknown id, or where the world has no
    /// noises at hand (growth and commands on the live level).
    fn noise(&mut self, id: &str, x: f64, y: f64, z: f64) -> Option<f64>;
    /// The dimension's noise router field `field` (`"temperature"`, `"vegetation"`,
    /// `"continents"`, `"erosion"`, `"depth"`, `"ridges"`, `"final_density"`) at the block `pos`:
    /// what Lithostitched's `sample_noise_router` reads. `None` for another field, or where the
    /// world has no router at hand.
    fn noise_router(&mut self, field: &str, pos: [i32; 3]) -> Option<f64>;
    /// Whether a piece of a structure (one of `structures` by id, such as
    /// `"minecraft:village_plains"`, or any when empty) lies within `search_range` blocks of `pos`
    /// (at most 64): Lithostitched's `in_structure`. During decoration it sees the structures
    /// whose starts the decorated chunk references; elsewhere it answers `false`.
    fn in_structure(&mut self, pos: [i32; 3], search_range: u32, structures: &[&str]) -> bool;
    /// Place the decoded placed feature `index` ([`DecodedFeature::placed_features`]) at
    /// `pos`, modifiers and all, on this call's random and work budget: whether it placed
    /// anything. An `Err` (an unknown index, or a nested failure) is best returned as is: the
    /// game then ends the run with the nested failure's own reason.
    fn place_feature(&mut self, index: u32, pos: [i32; 3]) -> Result<bool, String>;
    /// Spend `units` of the run's work budget (65,536 for a decoration root): `false` once it is
    /// spent, and the game then ends the run as over budget. A long loop that does not write
    /// should charge for its steps.
    fn charge(&mut self, units: u32) -> bool;
}

/// A registered feature type.
pub(crate) struct FeatureTypeInfo {
    pub(crate) id: Box<str>,
    /// The `[mod] id` of the mod that registered it, for errors to name.
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn FeatureType>,
}

/// A registered placement modifier type.
pub(crate) struct PlacementModifierTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn PlacementModifierType>,
}

/// A registered block state provider type.
pub(crate) struct BlockStateProviderTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn BlockStateProviderType>,
}

/// Registered block state provider types for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn block_state_provider_type_declarations()
-> Vec<(&'static str, &'static str, Arc<dyn BlockStateProviderType>)> {
    crate::parts::installed_block_state_provider_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// Registered feature types for the hidden game integration boundary: each id, the `[mod] id`
/// of the mod that registered it, and its type.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn feature_type_declarations() -> Vec<(&'static str, &'static str, Arc<dyn FeatureType>)> {
    crate::parts::installed_feature_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// Registered placement modifier types for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn placement_modifier_type_declarations()
-> Vec<(&'static str, &'static str, Arc<dyn PlacementModifierType>)> {
    crate::parts::installed_placement_modifier_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}
