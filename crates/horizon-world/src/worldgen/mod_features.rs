//! Feature and placement modifier types a mod registers, handed over once at startup and looked
//! up when feature JSON names one (`{"type": "modid:boulder", ...}` as a configured feature, or as
//! a modifier in a placed feature's `placement`). A decoded one is a node of the feature graph, so
//! decoration, nested features, `/place feature` and growth all reach it the way they reach a
//! vanilla one. Like a mod's density function it runs on the worldgen worker threads and keeps no
//! mutable state; it reaches the world only through the [`ModWorldgenTarget`] of one call.
//!
//! With no mod types installed nothing changes: the tables are empty, a vanilla type never looks
//! at them, and an unknown type stays the decode error it was.
use super::{
    DecodeError,
    biome::BiomeId,
    block_predicate::PredicateBlockResolver,
    placement::{PlacementContext, PlacementQueryError},
};
use crate::{
    heightmap::HeightmapType,
    registry::{BlockRegistry, BlockStateId},
};
use horizon_core::random::RandomSource;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// What a decoded mod node asks the game to resolve once, at decode: the placed features it
/// places and the biome sets it tests, each later named by its index in these lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModNeeds {
    /// Placed features, each an id (`"minecraft:trees_plains"`) or an inline placed feature
    /// object, in [`ModWorldgenTarget::place_feature`]'s index order.
    pub placed_features: Vec<String>,
    /// Biome holder sets (`"#minecraft:is_forest"`, `"minecraft:plains"`, `[..]`), in
    /// [`ModWorldgenTarget::biome_in`]'s index order.
    pub biome_sets: Vec<String>,
}

/// A feature type's engine side, as the executable's adapter sees it.
pub trait ModFeatureType: Send + Sync {
    /// The `[mod] id` of the mod that registered it, which errors name.
    fn owner(&self) -> &str;
    /// One `{"type": "modid:name", ...}` object, as JSON text, into its feature; `Err` refuses
    /// the feature JSON that holds it.
    fn decode(&self, json: &str) -> Result<ModFeatureDecoded, String>;
}

/// A decoded mod feature and what it needs resolved.
pub struct ModFeatureDecoded {
    pub feature: Arc<dyn ModFeature>,
    pub needs: ModNeeds,
}

/// A decoded mod feature: vanilla's `Feature.place` at `origin`. `Ok(false)` is an ordinary
/// "placed nothing" (writes already made stay, as in vanilla); `Err` aborts the whole run.
pub trait ModFeature: Send + Sync {
    fn place(&self, target: &mut dyn ModWorldgenTarget, origin: [i32; 3]) -> Result<bool, String>;
}

/// A placement modifier type's engine side.
pub trait ModPlacementType: Send + Sync {
    /// The `[mod] id` of the mod that registered it.
    fn owner(&self) -> &str;
    /// One modifier object, as JSON text. A modifier's needs may name biome sets only.
    fn decode(&self, json: &str) -> Result<ModPlacementDecoded, String>;
}

/// A decoded mod placement modifier and what it needs resolved.
pub struct ModPlacementDecoded {
    pub modifier: Arc<dyn ModPlacement>,
    pub needs: ModNeeds,
}

/// A decoded mod placement modifier: vanilla's `PlacementModifier.modify` for one input
/// position, answering the output positions in order (duplicates kept).
pub trait ModPlacement: Send + Sync {
    fn modify(
        &self,
        target: &mut dyn ModWorldgenTarget,
        position: [i32; 3],
    ) -> Result<Vec<[i32; 3]>, String>;
}

/// A block state provider type's engine side.
pub trait ModStateProviderType: Send + Sync {
    /// The `[mod] id` of the mod that registered it.
    fn owner(&self) -> &str;
    /// One provider object, as JSON text. A provider's needs may name biome sets only.
    fn decode(&self, json: &str) -> Result<ModStateProviderDecoded, String>;
}

/// A decoded mod block state provider and what it needs resolved.
pub struct ModStateProviderDecoded {
    pub provider: Arc<dyn ModStateProvider>,
    pub needs: ModNeeds,
}

/// A decoded mod block state provider: vanilla's `BlockStateProvider.getOptionalState`, with
/// the calling feature's random and a read-only target.
pub trait ModStateProvider: Send + Sync {
    fn state(
        &self,
        target: &mut dyn ModWorldgenTarget,
        position: [i32; 3],
    ) -> Result<Option<BlockStateId>, String>;
}

/// Which of the tree's part registries a mod type is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModTreePartKind {
    Trunk,
    Foliage,
    Root,
    Decorator,
}

/// What a decoded tree part needs resolved, each later named by its index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModTreeNeeds {
    pub int_providers: Vec<String>,
    pub state_providers: Vec<String>,
    pub biome_sets: Vec<String>,
    /// A trunk's blocks it may grow through beside the tree's own replaceable ones (a block
    /// set, as `minecraft:upwards_branching_trunk_placer`'s `can_grow_through`).
    pub can_grow_through: Option<String>,
}

/// A decoded mod tree part.
#[derive(Clone)]
pub enum ModTreePart {
    Trunk(Arc<dyn ModTrunkPlacer>),
    Foliage(Arc<dyn ModFoliagePlacer>),
    Root(Arc<dyn ModRootPlacer>),
    Decorator(Arc<dyn ModTreeDecorator>),
}

/// A tree part type's engine side (any of the four registries).
pub trait ModTreePartType: Send + Sync {
    /// The `[mod] id` of the mod that registered it.
    fn owner(&self) -> &str;
    /// One part object, as JSON text; the part must be of the type's kind.
    fn decode(&self, json: &str) -> Result<(ModTreePart, ModTreeNeeds), String>;
}

/// The installed tree part types, by registry and id.
pub type ModTreePartTypes = BTreeMap<(ModTreePartKind, String), Arc<dyn ModTreePartType>>;

static MOD_TREE_PART_TYPES: OnceLock<ModTreePartTypes> = OnceLock::new();
static EMPTY_TREE_PARTS: ModTreePartTypes = BTreeMap::new();

/// Install the process-wide tree part type table once, before any world opens; a second
/// installation keeps the first.
pub fn install_mod_tree_part_types(types: ModTreePartTypes) -> Result<(), ModTreePartTypes> {
    MOD_TREE_PART_TYPES.set(types)
}
/// The installed tree part types: empty until the executable installs the mods'.
pub fn mod_tree_part_types() -> &'static ModTreePartTypes {
    MOD_TREE_PART_TYPES.get().unwrap_or(&EMPTY_TREE_PARTS)
}

/// Where foliage grows on a trunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModFoliageAttachment {
    pub pos: [i32; 3],
    pub radius_offset: i32,
    pub double_trunk: bool,
}

/// The tree one part call sees. Errors of the tree's own writes are kept and end the tree's
/// run once the mod returns.
/// As a [`ModWorldgenTarget`] it is the world, read-only, with the tree's random.
pub trait ModTreeTarget: ModWorldgenTarget {
    fn sample_int(&mut self, index: u32) -> Option<i32>;
    fn sample_state(&mut self, index: u32, pos: [i32; 3]) -> Option<BlockStateId>;
    fn valid_tree_pos(&mut self, pos: [i32; 3]) -> bool;
    fn is_free(&mut self, pos: [i32; 3]) -> bool;
    fn place_log(&mut self, pos: [i32; 3], axis: Option<char>) -> bool;
    fn place_below_trunk(&mut self, pos: [i32; 3]);
    fn place_leaf(&mut self, pos: [i32; 3]) -> bool;
    fn place_root(&mut self, pos: [i32; 3]);
    fn can_place_root(&mut self, pos: [i32; 3]) -> bool;
    fn set_decoration(&mut self, pos: [i32; 3], state: BlockStateId) -> bool;
    fn logs(&mut self) -> Vec<[i32; 3]>;
    fn leaves(&mut self) -> Vec<[i32; 3]>;
    fn roots(&mut self) -> Vec<[i32; 3]>;
}

pub trait ModTrunkPlacer: Send + Sync {
    fn place_trunk(
        &self,
        target: &mut dyn ModTreeTarget,
        free_tree_height: i32,
        origin: [i32; 3],
    ) -> Result<Vec<ModFoliageAttachment>, String>;
}
pub trait ModFoliagePlacer: Send + Sync {
    fn foliage_height(
        &self,
        target: &mut dyn ModTreeTarget,
        tree_height: i32,
    ) -> Result<i32, String>;
    fn foliage_radius(
        &self,
        target: &mut dyn ModTreeTarget,
        trunk_height: i32,
        radius: i32,
    ) -> Result<i32, String>;
    #[allow(clippy::too_many_arguments)]
    fn create_foliage(
        &self,
        target: &mut dyn ModTreeTarget,
        max_free_tree_height: i32,
        attachment: ModFoliageAttachment,
        foliage_height: i32,
        foliage_radius: i32,
        offset: i32,
    ) -> Result<(), String>;
}
pub trait ModRootPlacer: Send + Sync {
    fn place_roots(
        &self,
        target: &mut dyn ModTreeTarget,
        origin: [i32; 3],
        trunk_origin: [i32; 3],
    ) -> Result<bool, String>;
}
pub trait ModTreeDecorator: Send + Sync {
    fn place(&self, target: &mut dyn ModTreeTarget) -> Result<(), String>;
}

/// The work one mod tree part call may spend on its world reads.
pub(super) const TREE_PART_BUDGET: usize = 1 << 16;

/// The world one mod call sees: the region being decorated (or the live level for growth and
/// commands), the caller's own random and its work budget. Reads outside the region answer
/// `None`/`false`; a write outside it answers `false` and loads nothing.
pub trait ModWorldgenTarget {
    /// The block registry the states belong to, when the world has one.
    fn registry(&self) -> Option<&BlockRegistry>;
    /// `nextInt(bound)`; `None` (and no draw) for a bound below 1.
    fn next_int(&mut self, bound: i32) -> Option<i32>;
    fn next_long(&mut self) -> i64;
    fn next_float(&mut self) -> f32;
    fn next_double(&mut self) -> f64;
    fn next_boolean(&mut self) -> bool;
    fn block(&mut self, position: [i32; 3]) -> Option<BlockStateId>;
    /// `WorldGenLevel.setBlock(pos, state, flags)`.
    fn set_block(&mut self, position: [i32; 3], state: BlockStateId, flags: i32) -> bool;
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32>;
    fn min_y(&mut self) -> Option<i32>;
    fn max_y(&mut self) -> Option<i32>;
    fn sea_level(&mut self) -> Option<i32>;
    fn seed(&mut self) -> Option<i64>;
    /// Whether the biome at `position` is in the node's biome set `set`.
    fn biome_in(&mut self, set: usize, position: [i32; 3]) -> bool;
    fn block_matches_tag(&mut self, position: [i32; 3], tag: &str) -> bool;
    /// The world's seeded noise `id` at `at`; `None` where the world has no such noise or none
    /// at hand (`world_noise`).
    fn sample_noise(&mut self, id: &str, at: [f64; 3]) -> Option<f64>;
    /// The dimension's noise router field `field` at `position`.
    fn sample_router(&mut self, field: &str, position: [i32; 3]) -> Option<f64>;
    /// Whether a structure piece (of `structures`, or any) is within `range` blocks of
    /// `position`; `false` where the world cannot tell.
    fn structure_near(&mut self, position: [i32; 3], range: i32, structures: &[&str]) -> bool;
    /// Place the node's placed feature `index` at `position`, on the same random and budget.
    fn place_feature(&mut self, index: usize, position: [i32; 3]) -> Result<bool, String>;
    /// Spend `units` of the run's work budget; `false` once it is spent (the call should stop).
    fn charge(&mut self, units: u32) -> bool;
}

/// The installed feature types, `modid:boulder` → type.
pub type ModFeatureTypes = BTreeMap<String, Arc<dyn ModFeatureType>>;
/// The installed placement modifier types, `modid:noise_slope` → type.
pub type ModPlacementTypes = BTreeMap<String, Arc<dyn ModPlacementType>>;
/// The installed block state provider types, `modid:ground_cover` → type.
pub type ModStateProviderTypes = BTreeMap<String, Arc<dyn ModStateProviderType>>;

static MOD_FEATURE_TYPES: OnceLock<ModFeatureTypes> = OnceLock::new();
static MOD_PLACEMENT_TYPES: OnceLock<ModPlacementTypes> = OnceLock::new();
static EMPTY_FEATURES: ModFeatureTypes = BTreeMap::new();
static EMPTY_PLACEMENTS: ModPlacementTypes = BTreeMap::new();
static MOD_STATE_PROVIDER_TYPES: OnceLock<ModStateProviderTypes> = OnceLock::new();
static EMPTY_STATE_PROVIDERS: ModStateProviderTypes = BTreeMap::new();

/// Install the process-wide block state provider type table once, before any world opens; a
/// second installation keeps the first.
pub fn install_mod_state_provider_types(
    types: ModStateProviderTypes,
) -> Result<(), ModStateProviderTypes> {
    MOD_STATE_PROVIDER_TYPES.set(types)
}
/// The installed block state provider types: empty until the executable installs the mods'.
pub fn mod_state_provider_types() -> &'static ModStateProviderTypes {
    MOD_STATE_PROVIDER_TYPES
        .get()
        .unwrap_or(&EMPTY_STATE_PROVIDERS)
}

/// Install the process-wide feature type table once, before any world opens; a second
/// installation keeps the first.
pub fn install_mod_feature_types(types: ModFeatureTypes) -> Result<(), ModFeatureTypes> {
    MOD_FEATURE_TYPES.set(types)
}
/// The installed feature types: empty until the executable installs the mods'.
pub fn mod_feature_types() -> &'static ModFeatureTypes {
    MOD_FEATURE_TYPES.get().unwrap_or(&EMPTY_FEATURES)
}
/// Install the process-wide placement modifier type table once.
pub fn install_mod_placement_types(types: ModPlacementTypes) -> Result<(), ModPlacementTypes> {
    MOD_PLACEMENT_TYPES.set(types)
}
/// The installed placement modifier types.
pub fn mod_placement_types() -> &'static ModPlacementTypes {
    MOD_PLACEMENT_TYPES.get().unwrap_or(&EMPTY_PLACEMENTS)
}

/// The JSON key the feature catalog writes a mod feature's expanded placed features under, so a
/// named child (`"modid:rock_patch"`) reaches the decoder inline, as vanilla's own nested
/// features do.
pub(crate) const EXPANDED_CHILDREN: &str = "horizon:placed_features";

/// The most placed features or biome sets one node may ask for.
const MAX_NEEDS: usize = 1024;
/// The most positions one modifier call may answer.
pub(crate) const MAX_OUTPUTS: usize = 65536;

/// Decode a mod feature's node: the mod's own decode, then its needs.
pub(super) fn decode_feature(
    kind: &str,
    json: &str,
    blocks: Option<&dyn PredicateBlockResolver>,
    mut placed: impl FnMut(&str) -> Result<super::feature_graph::PlacedFeatureDefinition, DecodeError>,
) -> Result<Option<ModFeatureNode>, DecodeError> {
    let Some(ty) = mod_feature_types().get(kind) else {
        return Ok(None);
    };
    // The catalog expanded named children in place, under a key of its own the mod never sees;
    // a feature decoded outside the catalog keeps the mod's own list (inline objects only).
    let mut object: super::Object = serde_json::from_str(json)?;
    let expanded = object.remove(EXPANDED_CHILDREN);
    let own;
    let json = if expanded.is_some() {
        own = serde_json::to_string(&object)?;
        own.as_str()
    } else {
        json
    };
    let decoded = ty
        .decode(json)
        .map_err(|e| DecodeError::Registry(format!("mod {} feature {kind}: {e}", ty.owner())))?;
    let needs = decoded.needs;
    if needs.placed_features.len() > MAX_NEEDS || needs.biome_sets.len() > MAX_NEEDS {
        return Err(DecodeError::Field("mod feature needs"));
    }
    let children: Vec<Box<serde_json::value::RawValue>> = match expanded {
        Some(raw) => serde_json::from_str(raw.get())?,
        None => needs
            .placed_features
            .iter()
            .map(|child| serde_json::value::RawValue::from_string(child.clone()))
            .collect::<Result<_, _>>()?,
    };
    if children.len() != needs.placed_features.len() {
        return Err(DecodeError::Field("mod feature placed features"));
    }
    let children = children
        .iter()
        .map(|raw| placed(raw.get()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(ModFeatureNode {
        id: kind.to_owned(),
        feature: decoded.feature,
        children,
        biomes: biome_sets(&needs.biome_sets, blocks)?,
    }))
}

/// The placed features a mod feature object asks for, for the catalog to expand named ones;
/// `None` for a type no mod registered.
pub(super) fn feature_children(kind: &str, json: &str) -> Result<Option<Vec<String>>, DecodeError> {
    let Some(ty) = mod_feature_types().get(kind) else {
        return Ok(None);
    };
    let decoded = ty
        .decode(json)
        .map_err(|e| DecodeError::Registry(format!("mod {} feature {kind}: {e}", ty.owner())))?;
    if decoded.needs.placed_features.len() > MAX_NEEDS {
        return Err(DecodeError::Field("mod feature needs"));
    }
    Ok(Some(decoded.needs.placed_features))
}

/// Decode a mod placement modifier.
pub(super) fn decode_placement(
    kind: &str,
    json: &str,
    blocks: Option<&dyn PredicateBlockResolver>,
) -> Result<Option<ModPlacementNode>, DecodeError> {
    let Some(ty) = mod_placement_types().get(kind) else {
        return Ok(None);
    };
    let decoded = ty.decode(json).map_err(|e| {
        DecodeError::Registry(format!("mod {} placement modifier {kind}: {e}", ty.owner()))
    })?;
    if !decoded.needs.placed_features.is_empty() {
        return Err(DecodeError::Field(
            "a placement modifier places no features",
        ));
    }
    if decoded.needs.biome_sets.len() > MAX_NEEDS {
        return Err(DecodeError::Field("mod placement needs"));
    }
    Ok(Some(ModPlacementNode {
        id: kind.to_owned(),
        modifier: decoded.modifier,
        biomes: biome_sets(&decoded.needs.biome_sets, blocks)?,
    }))
}

/// Decode a mod block state provider.
pub(super) fn decode_state_provider(
    kind: &str,
    json: &str,
    blocks: &dyn PredicateBlockResolver,
) -> Result<Option<ModStateProviderNode>, DecodeError> {
    let Some(ty) = mod_state_provider_types().get(kind) else {
        return Ok(None);
    };
    let decoded = ty.decode(json).map_err(|e| {
        DecodeError::Registry(format!(
            "mod {} block state provider {kind}: {e}",
            ty.owner()
        ))
    })?;
    if !decoded.needs.placed_features.is_empty() {
        return Err(DecodeError::Field(
            "a block state provider places no features",
        ));
    }
    if decoded.needs.biome_sets.len() > MAX_NEEDS {
        return Err(DecodeError::Field("mod block state provider needs"));
    }
    Ok(Some(ModStateProviderNode {
        id: kind.to_owned(),
        provider: decoded.provider,
        biomes: biome_sets(&decoded.needs.biome_sets, Some(blocks))?,
    }))
}

pub(super) fn biome_sets(
    sets: &[String],
    blocks: Option<&dyn PredicateBlockResolver>,
) -> Result<Arc<[Arc<BTreeSet<BiomeId>>]>, DecodeError> {
    if sets.is_empty() {
        return Ok(Arc::new([]));
    }
    let blocks = blocks.ok_or(DecodeError::Field("mod node biome registry"))?;
    sets.iter()
        .map(|set| blocks.predicate_biome_set(set))
        .collect()
}

/// A decoded mod feature in the graph.
#[derive(Clone)]
pub struct ModFeatureNode {
    pub(super) id: String,
    pub(super) feature: Arc<dyn ModFeature>,
    pub(super) children: Vec<super::feature_graph::PlacedFeatureDefinition>,
    pub(super) biomes: Arc<[Arc<BTreeSet<BiomeId>>]>,
}
impl std::fmt::Debug for ModFeatureNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModFeatureNode")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A decoded mod placement modifier in a chain.
#[derive(Clone)]
pub struct ModPlacementNode {
    pub(super) id: String,
    pub(super) modifier: Arc<dyn ModPlacement>,
    pub(super) biomes: Arc<[Arc<BTreeSet<BiomeId>>]>,
}
impl std::fmt::Debug for ModPlacementNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModPlacementNode")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// A decoded mod block state provider in a feature's configuration.
#[derive(Clone)]
pub struct ModStateProviderNode {
    pub(super) id: String,
    pub(super) provider: Arc<dyn ModStateProvider>,
    pub(super) biomes: Arc<[Arc<BTreeSet<BiomeId>>]>,
}
impl std::fmt::Debug for ModStateProviderNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModStateProviderNode")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
/// The work a mod block state provider call may spend: it asks for one state.
pub(super) const STATE_PROVIDER_BUDGET: usize = 4096;

/// What a target can do beyond reading: a feature's writes and nested features, which a
/// placement modifier's target refuses.
pub(super) trait TargetAccess<W, R> {
    fn block(&self, world: &mut W, position: [i32; 3]) -> Option<BlockStateId>;
    fn set_block(&self, world: &mut W, position: [i32; 3], state: BlockStateId, flags: i32)
    -> bool;
    fn place_nested(
        &self,
        index: usize,
        world: &mut W,
        random: &mut R,
        position: [i32; 3],
    ) -> Result<bool, String>;
}
/// A placement modifier's access: reads only.
pub(super) struct ReadOnly;
impl<W: PlacementContext, R> TargetAccess<W, R> for ReadOnly {
    fn block(&self, world: &mut W, position: [i32; 3]) -> Option<BlockStateId> {
        world.block_state(position).ok()
    }
    fn set_block(&self, _: &mut W, _: [i32; 3], _: BlockStateId, _: i32) -> bool {
        false
    }
    fn place_nested(&self, _: usize, _: &mut W, _: &mut R, _: [i32; 3]) -> Result<bool, String> {
        Err("a placement modifier places no features".into())
    }
}

/// The engine world of one mod call. A world error (as opposed to an ordinary "outside" answer)
/// is kept and ends the call's run once the mod returns, as it would end a vanilla feature's.
pub(super) struct Target<'a, W, R, N> {
    pub(super) world: &'a mut W,
    pub(super) random: &'a mut R,
    pub(super) biomes: &'a [Arc<BTreeSet<BiomeId>>],
    pub(super) access: &'a N,
    pub(super) remaining: &'a std::cell::Cell<usize>,
    pub(super) error: Option<PlacementQueryError>,
}
impl<W, R, N> Target<'_, W, R, N> {
    fn keep<T>(&mut self, result: Result<T, PlacementQueryError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(PlacementQueryError::Unavailable) => None,
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }
}
impl<W, R, N> ModWorldgenTarget for Target<'_, W, R, N>
where
    W: PlacementContext,
    R: RandomSource,
    N: TargetAccess<W, R>,
{
    fn registry(&self) -> Option<&BlockRegistry> {
        self.world.block_registry()
    }
    fn next_int(&mut self, bound: i32) -> Option<i32> {
        self.random.next_int_bound(bound).ok()
    }
    fn next_long(&mut self) -> i64 {
        self.random.next_long()
    }
    fn next_float(&mut self) -> f32 {
        self.random.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.random.next_double()
    }
    fn next_boolean(&mut self) -> bool {
        self.random.next_boolean()
    }
    fn block(&mut self, position: [i32; 3]) -> Option<BlockStateId> {
        self.access.block(self.world, position)
    }
    fn set_block(&mut self, position: [i32; 3], state: BlockStateId, flags: i32) -> bool {
        self.charge(1) && self.access.set_block(self.world, position, state, flags)
    }
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32> {
        let height = self.world.height(kind, x, z);
        self.keep(height)
    }
    fn min_y(&mut self) -> Option<i32> {
        let y = self.world.min_y();
        self.keep(y)
    }
    fn max_y(&mut self) -> Option<i32> {
        let y = self.world.max_y();
        self.keep(y)
    }
    fn sea_level(&mut self) -> Option<i32> {
        let level = self.world.sea_level();
        self.keep(level)
    }
    fn seed(&mut self) -> Option<i64> {
        let seed = self.world.world_seed();
        self.keep(seed)
    }
    fn biome_in(&mut self, set: usize, position: [i32; 3]) -> bool {
        let Some(biomes) = self.biomes.get(set).cloned() else {
            return false;
        };
        let biome = self.world.biome_identity(position);
        self.keep(biome)
            .is_some_and(|biome| biomes.contains(&biome))
    }
    fn block_matches_tag(&mut self, position: [i32; 3], tag: &str) -> bool {
        let matches = self.world.block_matches_tag(position, tag);
        self.keep(matches).unwrap_or(false)
    }
    fn sample_noise(&mut self, id: &str, at: [f64; 3]) -> Option<f64> {
        let value = self.world.sample_noise(id, at);
        self.keep(value)
    }
    fn sample_router(&mut self, field: &str, position: [i32; 3]) -> Option<f64> {
        let value = self.world.sample_router(field, position);
        self.keep(value)
    }
    fn structure_near(&mut self, position: [i32; 3], range: i32, structures: &[&str]) -> bool {
        let near = self.world.structure_near(position, range, structures);
        self.keep(near).unwrap_or(false)
    }
    fn place_feature(&mut self, index: usize, position: [i32; 3]) -> Result<bool, String> {
        self.access
            .place_nested(index, self.world, self.random, position)
    }
    fn charge(&mut self, units: u32) -> bool {
        match self.remaining.get().checked_sub(units as usize) {
            Some(left) => {
                self.remaining.set(left);
                true
            }
            None => {
                self.remaining.set(0);
                false
            }
        }
    }
}

#[cfg(test)]
#[path = "mod_features_tests.rs"]
mod tests;
