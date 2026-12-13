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
    /// A trunk's blocks it grows through beside the tree's replaceable ones, as a block set
    /// (`["minecraft:snow"]`, `"#minecraft:mangrove_logs_can_grow_through"`): vanilla's
    /// `UpwardsBranchingTrunkPlacer.validTreePos`. [`TreeContext::valid_tree_pos`],
    /// [`TreeContext::is_free`] and [`TreeContext::place_log`] accept them. Only a trunk may
    /// name them; another part's refuses the tree.
    pub can_grow_through: Option<String>,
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

/// Vanilla's `FoliagePlacer.placeLeavesRow`: one square layer of leaves at height `y` above
/// `origin`, `radius` out (one more on the positive sides for a double trunk), each position
/// tried with [`TreeContext::place_leaf`] unless `should_skip` says to skip it.
///
/// `should_skip` is the placer's `shouldSkipLocation`: it is asked with the distances from the
/// trunk (`shouldSkipLocationSigned`'s folding, the nearer of the two trunk columns for a
/// double trunk), then `y`, `radius` and `double_trunk`, in the same order as vanilla, so a
/// placer that draws from the tree's random in it draws as vanilla's does.
pub fn place_leaves_row(
    context: &mut dyn TreeContext,
    origin: [i32; 3],
    radius: i32,
    y: i32,
    double_trunk: bool,
    should_skip: &mut dyn FnMut(&mut dyn TreeContext, i32, i32, i32, i32, bool) -> bool,
) {
    let offset = i32::from(double_trunk);
    let fold = |d: i32| {
        if double_trunk {
            d.wrapping_abs().min(d.wrapping_sub(1).wrapping_abs())
        } else {
            d.wrapping_abs()
        }
    };
    let mut dx = radius.wrapping_neg();
    while dx <= radius.wrapping_add(offset) {
        let mut dz = radius.wrapping_neg();
        while dz <= radius.wrapping_add(offset) {
            if !should_skip(context, fold(dx), y, fold(dz), radius, double_trunk) {
                let [x, oy, z] = origin;
                context.place_leaf([
                    x.wrapping_add(dx),
                    oy.wrapping_add(y),
                    z.wrapping_add(dz),
                ]);
            }
            dz += 1;
        }
        dx += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records the leaves a helper places.
    #[derive(Default)]
    struct Leaves(Vec<[i32; 3]>);
    impl TreeContext for Leaves {
        fn world(&mut self) -> &mut dyn FeatureContext {
            unreachable!("the helper reads no world")
        }
        fn sample_int(&mut self, _: u32) -> Option<i32> {
            None
        }
        fn sample_state(&mut self, _: u32, _: [i32; 3]) -> Option<BlockState> {
            None
        }
        fn valid_tree_pos(&mut self, _: [i32; 3]) -> bool {
            true
        }
        fn is_free(&mut self, _: [i32; 3]) -> bool {
            true
        }
        fn place_log(&mut self, _: [i32; 3], _: Option<char>) -> bool {
            false
        }
        fn place_below_trunk(&mut self, _: [i32; 3]) {}
        fn place_leaf(&mut self, pos: [i32; 3]) -> bool {
            self.0.push(pos);
            true
        }
        fn place_root(&mut self, _: [i32; 3]) {}
        fn can_place_root(&mut self, _: [i32; 3]) -> bool {
            false
        }
        fn set_decoration(&mut self, _: [i32; 3], _: BlockState) -> bool {
            false
        }
        fn logs(&mut self) -> Vec<[i32; 3]> {
            Vec::new()
        }
        fn leaves(&mut self) -> Vec<[i32; 3]> {
            Vec::new()
        }
        fn roots(&mut self) -> Vec<[i32; 3]> {
            Vec::new()
        }
    }

    /// The row covers vanilla's square in vanilla's order, asks with folded distances, and
    /// places what the placer keeps: blob foliage's corner skip leaves a plus.
    #[test]
    fn a_leaves_row_is_vanillas() {
        let mut context = Leaves::default();
        let mut asked = Vec::new();
        place_leaves_row(&mut context, [10, 64, -5], 1, 2, false, &mut |_, x, y, z, r, d| {
            asked.push((x, y, z, r, d));
            x == r && z == r
        });
        assert_eq!(asked.len(), 9);
        assert_eq!(asked[0], (1, 2, 1, 1, false));
        assert_eq!(
            context.0,
            [[9, 66, -5], [10, 66, -6], [10, 66, -5], [10, 66, -4], [11, 66, -5]]
        );
        // A double trunk reaches one further on the positive sides, and both trunk columns
        // are at distance 0.
        let mut context = Leaves::default();
        let mut distances = Vec::new();
        place_leaves_row(&mut context, [0, 0, 0], 1, 0, true, &mut |_, x, _, z, _, _| {
            distances.push((x, z));
            false
        });
        assert_eq!(context.0.len(), 16);
        assert_eq!(context.0.last(), Some(&[2, 0, 2]));
        assert_eq!(distances[0], (1, 1));
        assert_eq!(distances[5], (0, 0));
        assert_eq!(distances[15], (1, 1));
    }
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
