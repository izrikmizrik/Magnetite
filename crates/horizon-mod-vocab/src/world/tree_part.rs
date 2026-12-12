//! Tree parts a mod registers: vanilla's `TrunkPlacerType`, `FoliagePlacerType`,
//! `RootPlacerType` and `TreeDecoratorType`, which a `minecraft:tree` feature's
//! `trunk_placer`, `foliage_placer`, `root_placer` and `decorators` can name.
//!
//! A part writes only through its [`TreeContext`]: logs, leaves, roots and decorations go
//! where the game's own placers would put them, through the tree's providers and the
//! tree's checks (`validTreePos`, persistent leaves, waterlogging), and the game records
//! each in the tree's layers, which later decorators and the leaves' distance update read.
use crate::wire::{Reader, Wire, WireError, Writer};
use crate::{BlockState, FeatureContext};
use std::sync::Arc;

crate::wire::wire_handlers::handler!(dyn TrunkPlacerType, "TrunkPlacerType");
crate::wire::wire_handlers::handler!(dyn TrunkPlacer, "TrunkPlacer");
crate::wire::wire_handlers::handler!(dyn FoliagePlacerType, "FoliagePlacerType");
crate::wire::wire_handlers::handler!(dyn FoliagePlacer, "FoliagePlacer");
crate::wire::wire_handlers::handler!(dyn RootPlacerType, "RootPlacerType");
crate::wire::wire_handlers::handler!(dyn RootPlacer, "RootPlacer");
crate::wire::wire_handlers::handler!(dyn TreeDecoratorType, "TreeDecoratorType");
crate::wire::wire_handlers::handler!(dyn TreeDecorator, "TreeDecorator");

/// A registered trunk placer type.
pub(crate) struct TrunkPlacerTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn TrunkPlacerType>,
}

/// The registered trunk placer types, for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn trunk_placer_type_declarations() -> Vec<(&'static str, &'static str, Arc<dyn TrunkPlacerType>)> {
    crate::parts::installed_trunk_placer_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// A registered foliage placer type.
pub(crate) struct FoliagePlacerTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn FoliagePlacerType>,
}

/// The registered foliage placer types, for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn foliage_placer_type_declarations() -> Vec<(&'static str, &'static str, Arc<dyn FoliagePlacerType>)> {
    crate::parts::installed_foliage_placer_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// A registered root placer type.
pub(crate) struct RootPlacerTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn RootPlacerType>,
}

/// The registered root placer types, for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn root_placer_type_declarations() -> Vec<(&'static str, &'static str, Arc<dyn RootPlacerType>)> {
    crate::parts::installed_root_placer_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// A registered tree decorator type.
pub(crate) struct TreeDecoratorTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn TreeDecoratorType>,
}

/// The registered tree decorator types, for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn tree_decorator_type_declarations() -> Vec<(&'static str, &'static str, Arc<dyn TreeDecoratorType>)> {
    crate::parts::installed_tree_decorator_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// What the game resolves once for a decoded tree part, each later named by its index.
// exhaustive: mods build it themselves as decode's answer
#[derive(Clone, Debug, Default, PartialEq, horizon_mod_api_macros::Wire)]
pub struct TreePartNeeds {
    /// Integer providers (`2`, `{"type": "minecraft:uniform", ...}`), drawn with
    /// [`TreeContext::sample_int`] in this order's indices.
    pub int_providers: Vec<String>,
    /// Block state providers (`{"type": "minecraft:simple_state_provider", ...}`, a mod's
    /// own), asked with [`TreeContext::sample_state`].
    pub state_providers: Vec<String>,
    /// Biome sets, tested with [`FeatureContext::biome_in`] on [`TreeContext::world`].
    pub biome_sets: Vec<String>,
}

/// Where foliage grows on a trunk: vanilla's `FoliagePlacer.FoliageAttachment`.
// exhaustive: a trunk placer builds them
#[derive(Clone, Copy, Debug, PartialEq, Eq, horizon_mod_api_macros::Wire)]
pub struct FoliageAttachment {
    /// Where the foliage is centred.
    pub pos: [i32; 3],
    /// Added to the foliage radius.
    pub radius_offset: i32,
    /// Whether the trunk below is two by two.
    pub double_trunk: bool,
}

/// The tree one part call sees.
pub trait TreeContext {
    /// The world, read-only (writes and nested features refused), and the tree's random.
    fn world(&mut self) -> &mut dyn FeatureContext;
    /// Draw integer provider `index` of the part's [`TreePartNeeds::int_providers`].
    fn sample_int(&mut self, index: u32) -> Option<i32>;
    /// Ask state provider `index` of [`TreePartNeeds::state_providers`] at `pos`.
    fn sample_state(&mut self, index: u32, pos: [i32; 3]) -> Option<BlockState>;
    /// `TrunkPlacer.validTreePos`.
    fn valid_tree_pos(&mut self, pos: [i32; 3]) -> bool;
    /// `TrunkPlacer.isFree`: a valid tree position or a log.
    fn is_free(&mut self, pos: [i32; 3]) -> bool;
    /// `TrunkPlacer.placeLog`: the tree's trunk provider at `pos`, turned to `axis`
    /// (`'x'`, `'y'`, `'z'`) when given, if `pos` is a valid tree position.
    fn place_log(&mut self, pos: [i32; 3], axis: Option<char>) -> bool;
    /// `TrunkPlacer.placeBelowTrunkBlock`: dirt (or the soil's own answer) under the trunk.
    fn place_below_trunk(&mut self, pos: [i32; 3]);
    /// `FoliagePlacer.tryPlaceLeaf`.
    fn place_leaf(&mut self, pos: [i32; 3]) -> bool;
    /// `RootPlacer.placeRoot`: the root placer's root provider (and its above-root block)
    /// where [`can_place_root`](Self::can_place_root) allows it.
    fn place_root(&mut self, pos: [i32; 3]);
    /// `RootPlacer.canPlaceRoot`.
    fn can_place_root(&mut self, pos: [i32; 3]) -> bool;
    /// `TreeDecorator.Context.setBlock`: a decoration.
    fn set_decoration(&mut self, pos: [i32; 3], state: BlockState) -> bool;
    /// The tree's logs, sorted by Y, as a decorator sees them; empty for other parts.
    fn logs(&mut self) -> Vec<[i32; 3]>;
    /// The tree's leaves, sorted by Y, as a decorator sees them; empty for other parts.
    fn leaves(&mut self) -> Vec<[i32; 3]>;
    /// The tree's roots, sorted by Y, as a decorator sees them; empty for other parts.
    fn roots(&mut self) -> Vec<[i32; 3]>;
}

/// A mod's trunk placer type. The game decodes the trunk placer's `base_height`,
/// `height_rand_a` and `height_rand_b` itself and draws the tree's height from them, as
/// vanilla's `TrunkPlacer.getTreeHeight` does.
pub trait TrunkPlacerType: Send + Sync + 'static {
    /// The whole placer object as JSON text; an `Err` refuses the tree.
    fn decode(&self, json: &str) -> Result<(Arc<dyn TrunkPlacer>, TreePartNeeds), String>;
}
/// One decoded trunk placer: vanilla's `TrunkPlacer.placeTrunk`.
pub trait TrunkPlacer: Send + Sync + 'static {
    /// Place the trunk of `free_tree_height` logs from `origin` with
    /// [`TreeContext::place_log`], answering where foliage grows.
    fn place_trunk(
        &self,
        context: &mut dyn TreeContext,
        free_tree_height: i32,
        origin: [i32; 3],
    ) -> Result<Vec<FoliageAttachment>, String>;
}

/// A mod's foliage placer type. The game decodes the placer's `radius` and `offset` itself.
pub trait FoliagePlacerType: Send + Sync + 'static {
    /// The whole placer object as JSON text; an `Err` refuses the tree.
    fn decode(&self, json: &str) -> Result<(Arc<dyn FoliagePlacer>, TreePartNeeds), String>;
}
/// One decoded foliage placer: vanilla's `FoliagePlacer`.
pub trait FoliagePlacer: Send + Sync + 'static {
    /// `foliageHeight`, drawn before the radius.
    fn foliage_height(&self, context: &mut dyn TreeContext, tree_height: i32)
    -> Result<i32, String>;
    /// `foliageRadius`: `radius` is the placer's `radius` already drawn, which vanilla's
    /// default answers as it is.
    fn foliage_radius(
        &self,
        context: &mut dyn TreeContext,
        trunk_height: i32,
        radius: i32,
    ) -> Result<i32, String> {
        let _ = (context, trunk_height);
        Ok(radius)
    }
    /// `createFoliage` at one attachment, with the placer's `offset` already drawn: place
    /// leaves with [`TreeContext::place_leaf`].
    fn create_foliage(
        &self,
        context: &mut dyn TreeContext,
        max_free_tree_height: i32,
        attachment: FoliageAttachment,
        foliage_height: i32,
        foliage_radius: i32,
        offset: i32,
    ) -> Result<(), String>;
}

/// A mod's root placer type. The game decodes the placer's `trunk_offset_y`,
/// `root_provider` and `above_root_placement` itself, for [`TreeContext::place_root`].
pub trait RootPlacerType: Send + Sync + 'static {
    /// The whole placer object as JSON text; an `Err` refuses the tree.
    fn decode(&self, json: &str) -> Result<(Arc<dyn RootPlacer>, TreePartNeeds), String>;
}
/// One decoded root placer: vanilla's `RootPlacer.placeRoots`.
pub trait RootPlacer: Send + Sync + 'static {
    /// Place roots between `origin` and the trunk's `trunk_origin`; `false` places no tree.
    fn place_roots(
        &self,
        context: &mut dyn TreeContext,
        origin: [i32; 3],
        trunk_origin: [i32; 3],
    ) -> Result<bool, String>;
}

/// A mod's tree decorator type.
pub trait TreeDecoratorType: Send + Sync + 'static {
    /// The whole decorator object as JSON text; an `Err` refuses the tree.
    fn decode(&self, json: &str) -> Result<(Arc<dyn TreeDecorator>, TreePartNeeds), String>;
}
/// One decoded tree decorator: vanilla's `TreeDecorator.place`, run after the tree grew.
pub trait TreeDecorator: Send + Sync + 'static {
    /// Decorate the tree: read [`TreeContext::logs`], [`leaves`](TreeContext::leaves) and
    /// [`roots`](TreeContext::roots), write with [`TreeContext::set_decoration`].
    fn place(&self, context: &mut dyn TreeContext) -> Result<(), String>;
}
