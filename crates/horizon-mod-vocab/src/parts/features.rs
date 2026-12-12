use super::*;
/// The feature types registered at startup, for the executable to hand to the engine.
pub(crate) fn installed_feature_type_list()
-> &'static [crate::world::feature_type::FeatureTypeInfo] {
    installed().map_or(&[], |installed| installed.feature_types.as_slice())
}

/// The placement modifier types registered at startup, for the executable to hand to the engine.
pub(crate) fn installed_placement_modifier_type_list()
-> &'static [crate::world::feature_type::PlacementModifierTypeInfo] {
    installed().map_or(&[], |installed| installed.placement_modifier_types.as_slice())
}

/// The block state provider types registered at startup, for the executable to hand to the
/// engine.
pub(crate) fn installed_block_state_provider_type_list()
-> &'static [crate::world::feature_type::BlockStateProviderTypeInfo] {
    installed().map_or(&[], |installed| installed.block_state_provider_types.as_slice())
}

impl dyn Registrar + '_ {
    /// Register feature type `name` (`boulder` or `mymod:boulder`) once at startup, the way
    /// NeoForge's `FEATURE` registry registers one: any configured feature JSON (a data pack's,
    /// an inline one in a placed feature, another feature's nested one) can then use
    /// `{"type": "mymod:boulder", ...}`, and `ty` decodes that object. The game's decoration,
    /// nested features, `/place feature` and growth run it where they would run a vanilla
    /// feature. Its [`Feature`](crate::Feature)s run on the worldgen worker threads. An unowned
    /// namespace, an empty name, a name with characters an id can't hold and an id registered
    /// twice refuse the mods at startup, naming the mod.
    pub fn register_feature_type<T: crate::FeatureType>(&mut self, name: &str, ty: T) {
        self.add_feature_type(name, Arc::new(ty));
    }
    /// Register placement modifier type `name` (`noise_slope` or `mymod:noise_slope`) once at
    /// startup, the way NeoForge's `PLACEMENT_MODIFIER_TYPE` registry registers one: a placed
    /// feature's `placement` can then hold `{"type": "mymod:noise_slope", ...}`, and `ty` decodes
    /// that object. Refused like [`register_feature_type`](Self::register_feature_type).
    pub fn register_placement_modifier_type<T: crate::PlacementModifierType>(
        &mut self,
        name: &str,
        ty: T,
    ) {
        self.add_placement_modifier_type(name, Arc::new(ty));
    }
    /// Register block state provider type `name` (`ground_cover` or `mymod:ground_cover`) once
    /// at startup, the way NeoForge's `BLOCK_STATE_PROVIDER_TYPE` registry registers one: any
    /// provider a feature names (`state_provider`, a tree's `trunk_provider`, ...) can then be
    /// `{"type": "mymod:ground_cover", ...}`, and `ty` decodes that object. Refused like
    /// [`register_feature_type`](Self::register_feature_type).
    pub fn register_block_state_provider_type<T: crate::BlockStateProviderType>(
        &mut self,
        name: &str,
        ty: T,
    ) {
        self.add_block_state_provider_type(name, Arc::new(ty));
    }
}

/// Registrar operations for feature and placement modifier types.
pub trait FeaturesRegistrar {
    /// Register feature type `name` with `ty`; mods reach it through `register_feature_type`.
    ///
    /// On WebAssembly, worker calls run under the linked group's store lock and call budget.
    fn add_feature_type(&mut self, name: &str, ty: Arc<dyn crate::FeatureType>);
    /// Register placement modifier type `name` with `ty`; mods reach it through
    /// `register_placement_modifier_type`.
    ///
    /// On WebAssembly, worker calls run under the linked group's store lock and call budget.
    fn add_placement_modifier_type(&mut self, name: &str, ty: Arc<dyn crate::PlacementModifierType>);
    /// Register block state provider type `name` with `ty`; mods reach it through
    /// `register_block_state_provider_type`.
    ///
    /// On WebAssembly, worker calls run under the linked group's store lock and call budget.
    fn add_block_state_provider_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::BlockStateProviderType>,
    );
}
