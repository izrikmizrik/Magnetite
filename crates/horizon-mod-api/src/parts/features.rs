//! Feature and placement modifier type registration.
use super::*;
use horizon_core::level_id::valid_level_id;

impl PartRegistrar {
    /// The registered id for a worldgen type `name`, or the refusal: the namespace must be the
    /// mod's own, the name an id's, and the id not taken by `taken`.
    pub(super) fn worldgen_type_id(
        &mut self,
        what: &str,
        name: &str,
        taken: impl Fn(&Self, &str) -> bool,
    ) -> Option<String> {
        let id = match self.owned_declaration_id(name) {
            Ok(id) => id,
            Err(reason) => {
                self.refused.push(reason);
                return None;
            }
        };
        let refusal = if !valid_level_id(&id) {
            Some(format!(
                "{} registered {what} {id:?}, whose name must be lowercase letters, digits and \
                 _ . - with / between segments, none empty, `.` or `..`",
                self.mod_id
            ))
        } else if taken(self, &id) {
            Some(format!("{} registered {what} {id} twice", self.mod_id))
        } else {
            None
        };
        match refusal {
            Some(refusal) => {
                self.refused.push(refusal);
                None
            }
            None => Some(id),
        }
    }
}

impl FeaturesRegistrar for PartRegistrar {
    fn add_feature_type(&mut self, name: &str, ty: Arc<dyn crate::FeatureType>) {
        let Some(id) = self.worldgen_type_id("feature type", name, |r, id| {
            r.feature_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.feature_types.push(FeatureTypeInfo {
            id: id.into(),
            mod_id: self.mod_id,
            ty,
        });
    }
    fn add_placement_modifier_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::PlacementModifierType>,
    ) {
        let Some(id) = self.worldgen_type_id("placement modifier type", name, |r, id| {
            r.placement_modifier_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.placement_modifier_types
            .push(PlacementModifierTypeInfo {
                id: id.into(),
                mod_id: self.mod_id,
                ty,
            });
    }
    fn add_block_state_provider_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::BlockStateProviderType>,
    ) {
        let Some(id) = self.worldgen_type_id("block state provider type", name, |r, id| {
            r.block_state_provider_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.block_state_provider_types
            .push(BlockStateProviderTypeInfo {
                id: id.into(),
                mod_id: self.mod_id,
                ty,
            });
    }
    fn add_trunk_placer_type(&mut self, name: &str, ty: Arc<dyn crate::TrunkPlacerType>) {
        let Some(id) = self.worldgen_type_id("trunk placer type", name, |r, id| {
            r.trunk_placer_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.trunk_placer_types.push(TrunkPlacerTypeInfo {
            id: id.into(),
            mod_id: self.mod_id,
            ty,
        });
    }
    fn add_foliage_placer_type(&mut self, name: &str, ty: Arc<dyn crate::FoliagePlacerType>) {
        let Some(id) = self.worldgen_type_id("foliage placer type", name, |r, id| {
            r.foliage_placer_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.foliage_placer_types.push(FoliagePlacerTypeInfo {
            id: id.into(),
            mod_id: self.mod_id,
            ty,
        });
    }
    fn add_root_placer_type(&mut self, name: &str, ty: Arc<dyn crate::RootPlacerType>) {
        let Some(id) = self.worldgen_type_id("root placer type", name, |r, id| {
            r.root_placer_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.root_placer_types.push(RootPlacerTypeInfo {
            id: id.into(),
            mod_id: self.mod_id,
            ty,
        });
    }
    fn add_tree_decorator_type(&mut self, name: &str, ty: Arc<dyn crate::TreeDecoratorType>) {
        let Some(id) = self.worldgen_type_id("tree decorator type", name, |r, id| {
            r.tree_decorator_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.tree_decorator_types.push(TreeDecoratorTypeInfo {
            id: id.into(),
            mod_id: self.mod_id,
            ty,
        });
    }
}

/// Fixtures that tests of other crates use to install Parts.
#[cfg(any(test, feature = "testing"))]
pub mod tests {
    #[cfg(test)]
    use super::*;
    #[cfg(test)]
    use crate::*;

    #[cfg(test)]
    struct Rock;
    #[cfg(test)]
    impl mod_api::Feature for Rock {
        fn place(&self, _: &mut dyn mod_api::FeatureContext, _: [i32; 3]) -> Result<bool, String> {
            Ok(true)
        }
    }
    #[cfg(test)]
    struct RockType;
    #[cfg(test)]
    impl mod_api::FeatureType for RockType {
        fn decode(&self, _: &str) -> Result<mod_api::DecodedFeature, String> {
            Ok(mod_api::DecodedFeature::new(Arc::new(Rock)))
        }
    }
    #[cfg(test)]
    struct Here;
    #[cfg(test)]
    impl mod_api::PlacementModifier for Here {
        fn modify(
            &self,
            _: &mut dyn mod_api::FeatureContext,
            position: [i32; 3],
        ) -> Result<Vec<[i32; 3]>, String> {
            Ok(vec![position])
        }
    }
    #[cfg(test)]
    struct HereType;
    #[cfg(test)]
    impl mod_api::PlacementModifierType for HereType {
        fn decode(&self, _: &str) -> Result<mod_api::DecodedPlacementModifier, String> {
            Ok(mod_api::DecodedPlacementModifier::new(Arc::new(Here)))
        }
    }

    #[cfg(test)]
    struct Moss;
    #[cfg(test)]
    impl mod_api::BlockStateProvider for Moss {
        fn state(
            &self,
            _: &mut dyn mod_api::FeatureContext,
            _: [i32; 3],
        ) -> Result<Option<mod_api::BlockState>, String> {
            Ok(None)
        }
    }
    #[cfg(test)]
    struct MossType;
    #[cfg(test)]
    impl mod_api::BlockStateProviderType for MossType {
        fn decode(&self, _: &str) -> Result<mod_api::DecodedBlockStateProvider, String> {
            Ok(mod_api::DecodedBlockStateProvider::new(Arc::new(Moss)))
        }
    }

    /// Feature and placement modifier types register under the mod's namespace; a type
    /// registered twice or outside it refuses the mods at startup, naming the mod.
    #[test]
    pub(crate) fn feature_and_placement_modifier_types_register_and_refuse() {
        struct Valid;
        #[mod_api::__subscriptions]
        impl Hooks for Valid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_feature_type("rock", RockType);
                r.register_placement_modifier_type("here", HereType);
                r.register_block_state_provider_type("moss", MossType);
            }
        }
        crate::parts::tests::install_parts_fixture(&[ModEntry::new("test", Box::new(Valid))])
            .unwrap();
        let features = crate::__private::feature_type_declarations();
        assert_eq!(features.len(), 1);
        assert_eq!((features[0].0, features[0].1), ("test:rock", "test"));
        let modifiers = crate::__private::placement_modifier_type_declarations();
        assert_eq!(modifiers.len(), 1);
        assert_eq!(modifiers[0].0, "test:here");
        let providers = crate::__private::block_state_provider_type_declarations();
        assert_eq!(providers.len(), 1);
        assert_eq!((providers[0].0, providers[0].1), ("test:moss", "test"));

        struct Invalid;
        #[mod_api::__subscriptions]
        impl Hooks for Invalid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_feature_type("rock", RockType);
                r.register_feature_type("rock", RockType);
                r.register_placement_modifier_type("other:here", HereType);
                r.register_block_state_provider_type("Moss", MossType);
            }
        }
        let errors = install_parts(
            &[ModEntry::new("test", Box::new(Invalid))],
            &crate::parts::tests::rule_schema(),
            |_| false,
        )
        .unwrap_err();
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].contains("test registered feature type test:rock twice"));
        assert!(errors[1].contains("namespace"));
        assert!(errors[2].contains("invalid identifier \"test:Moss\""), "{errors:?}");
    }

    #[cfg(test)]
    struct Column;
    #[cfg(test)]
    impl mod_api::TrunkPlacer for Column {
        fn place_trunk(
            &self,
            _: &mut dyn mod_api::TreeContext,
            _: i32,
            _: [i32; 3],
        ) -> Result<Vec<mod_api::FoliageAttachment>, String> {
            Ok(Vec::new())
        }
    }
    #[cfg(test)]
    struct ColumnType;
    #[cfg(test)]
    impl mod_api::TrunkPlacerType for ColumnType {
        fn decode(
            &self,
            _: &str,
        ) -> Result<(Arc<dyn mod_api::TrunkPlacer>, mod_api::TreePartNeeds), String> {
            Ok((Arc::new(Column), mod_api::TreePartNeeds::default()))
        }
    }
    #[cfg(test)]
    struct Mark;
    #[cfg(test)]
    impl mod_api::TreeDecorator for Mark {
        fn place(&self, _: &mut dyn mod_api::TreeContext) -> Result<(), String> {
            Ok(())
        }
    }
    #[cfg(test)]
    struct MarkType;
    #[cfg(test)]
    impl mod_api::TreeDecoratorType for MarkType {
        fn decode(
            &self,
            _: &str,
        ) -> Result<(Arc<dyn mod_api::TreeDecorator>, mod_api::TreePartNeeds), String> {
            Ok((Arc::new(Mark), mod_api::TreePartNeeds::default()))
        }
    }

    /// Tree part types register in their own registries: one id may name a trunk placer and a
    /// decorator, but not two trunk placers.
    #[test]
    pub(crate) fn tree_part_types_register_and_refuse() {
        struct Valid;
        #[mod_api::__subscriptions]
        impl Hooks for Valid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_trunk_placer_type("column", ColumnType);
                r.register_tree_decorator_type("column", MarkType);
            }
        }
        crate::parts::tests::install_parts_fixture(&[ModEntry::new("test", Box::new(Valid))])
            .unwrap();
        let trunks = crate::__private::trunk_placer_type_declarations();
        assert_eq!(trunks.len(), 1);
        assert_eq!((trunks[0].0, trunks[0].1), ("test:column", "test"));
        assert_eq!(crate::__private::tree_decorator_type_declarations().len(), 1);
        assert!(crate::__private::foliage_placer_type_declarations().is_empty());
        assert!(crate::__private::root_placer_type_declarations().is_empty());

        struct Invalid;
        #[mod_api::__subscriptions]
        impl Hooks for Invalid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_trunk_placer_type("column", ColumnType);
                r.register_trunk_placer_type("column", ColumnType);
            }
        }
        let errors = install_parts(
            &[ModEntry::new("test", Box::new(Invalid))],
            &crate::parts::tests::rule_schema(),
            |_| false,
        )
        .unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("test registered trunk placer type test:column twice"));
    }
}
