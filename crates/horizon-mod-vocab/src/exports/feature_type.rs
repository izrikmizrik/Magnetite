pub use world::feature_type::{
    DecodedFeature, DecodedPlacementModifier, Feature, FeatureContext, FeatureType,
    PlacementModifier, PlacementModifierType,
};
mod __private {
    /// The feature and placement modifier types the mods registered, for the executable to hand
    /// to the engine before any world opens.
    pub use crate::world::feature_type::{
        feature_type_declarations, placement_modifier_type_declarations,
    };
}
