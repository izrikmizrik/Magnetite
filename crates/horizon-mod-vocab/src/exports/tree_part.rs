pub use world::tree_part::{
    FoliageAttachment, FoliagePlacer, FoliagePlacerType, RootPlacer, RootPlacerType,
    TreeContext, TreeDecorator, TreeDecoratorType, TreePartNeeds, TrunkPlacer, TrunkPlacerType,
    place_leaves_row,
};
mod __private {
    /// The tree part types the mods registered, for the executable to hand to the engine
    /// before any world opens.
    pub use crate::world::tree_part::{
        foliage_placer_type_declarations, root_placer_type_declarations,
        tree_decorator_type_declarations, trunk_placer_type_declarations,
    };
}
