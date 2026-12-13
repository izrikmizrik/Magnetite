//! Structure processor and processor condition type registration.
use super::*;

impl StructureProcessorsRegistrar for PartRegistrar {
    fn add_structure_processor_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::StructureProcessorType>,
    ) {
        let Some(id) = self.worldgen_type_id("structure processor type", name, |r, id| {
            r.structure_processor_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.structure_processor_types
            .push(StructureProcessorTypeInfo {
                id: id.into(),
                mod_id: self.mod_id,
                ty,
            });
    }
    fn add_processor_condition_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::ProcessorConditionType>,
    ) {
        let Some(id) = self.worldgen_type_id("processor condition type", name, |r, id| {
            r.processor_condition_types.iter().any(|t| *t.id == *id)
        }) else {
            return;
        };
        self.processor_condition_types
            .push(ProcessorConditionTypeInfo {
                id: id.into(),
                mod_id: self.mod_id,
                ty,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    struct Keep;
    impl mod_api::StructureProcessor for Keep {
        fn process(
            &self,
            _: &mut dyn mod_api::FeatureContext,
            _: [i32; 3],
            block: mod_api::ProcessedBlock,
        ) -> Result<Option<mod_api::ProcessedBlock>, String> {
            Ok(Some(block))
        }
    }
    struct KeepType;
    impl mod_api::StructureProcessorType for KeepType {
        fn decode(&self, _: &str) -> Result<Arc<dyn mod_api::StructureProcessor>, String> {
            Ok(Arc::new(Keep))
        }
    }
    struct Always;
    impl mod_api::ProcessorCondition for Always {
        fn test(
            &self,
            _: &mut dyn mod_api::FeatureContext,
            _: mod_api::ProcessedBlock,
            _: mod_api::BlockState,
        ) -> Result<bool, String> {
            Ok(true)
        }
    }
    struct AlwaysType;
    impl mod_api::ProcessorConditionType for AlwaysType {
        fn decode(&self, _: &str) -> Result<Arc<dyn mod_api::ProcessorCondition>, String> {
            Ok(Arc::new(Always))
        }
    }

    /// Processor and condition types register under the mod's namespace; one registered twice,
    /// outside it or under a bad name refuses the mods at startup, naming the mod.
    #[test]
    fn structure_processor_and_condition_types_register_and_refuse() {
        struct Valid;
        #[mod_api::__subscriptions]
        impl Hooks for Valid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_structure_processor_type("keep", KeepType);
                r.register_processor_condition_type("always", AlwaysType);
            }
        }
        crate::parts::tests::install_parts_fixture(&[ModEntry::new("test", Box::new(Valid))])
            .unwrap();
        let processors = crate::__private::structure_processor_type_declarations();
        assert_eq!(processors.len(), 1);
        assert_eq!((processors[0].0, processors[0].1), ("test:keep", "test"));
        let conditions = crate::__private::processor_condition_type_declarations();
        assert_eq!(conditions.len(), 1);
        assert_eq!((conditions[0].0, conditions[0].1), ("test:always", "test"));

        struct Invalid;
        #[mod_api::__subscriptions]
        impl Hooks for Invalid {
            fn register(&self, r: &mut dyn Registrar, _: &mod_api::RegistrationContext) {
                r.register_structure_processor_type("keep", KeepType);
                r.register_structure_processor_type("keep", KeepType);
                r.register_processor_condition_type("other:always", AlwaysType);
                r.register_processor_condition_type("Always", AlwaysType);
            }
        }
        let errors = install_parts(
            &[ModEntry::new("test", Box::new(Invalid))],
            &crate::parts::tests::rule_schema(),
            |_| false,
        )
        .unwrap_err();
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].contains("test registered structure processor type test:keep twice"));
        assert!(errors[1].contains("namespace"), "{errors:?}");
        assert!(errors[2].contains("invalid identifier \"test:Always\""), "{errors:?}");
    }
}
