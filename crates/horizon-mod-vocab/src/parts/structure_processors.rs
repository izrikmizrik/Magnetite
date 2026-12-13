use super::*;
/// The structure processor types registered at startup, for the executable to hand to the engine.
pub(crate) fn installed_structure_processor_type_list()
-> &'static [crate::world::structure_processor::StructureProcessorTypeInfo] {
    installed().map_or(&[], |installed| installed.structure_processor_types.as_slice())
}

/// The processor condition types registered at startup, for the executable to hand to the
/// engine.
pub(crate) fn installed_processor_condition_type_list()
-> &'static [crate::world::structure_processor::ProcessorConditionTypeInfo] {
    installed().map_or(&[], |installed| installed.processor_condition_types.as_slice())
}

impl dyn Registrar + '_ {
    /// Register structure processor type `name` (`mossy` or `mymod:mossy`) once at startup, the
    /// way NeoForge's `STRUCTURE_PROCESSOR` registry registers one: any processor list (a data
    /// pack's, a jigsaw pool element's, a structure's) can then hold
    /// `{"processor_type": "mymod:mossy", ...}`, and `ty` decodes that object. A name outside
    /// the mod's namespace, not an id's, or registered twice refuses the mods at startup,
    /// naming the mod.
    pub fn register_structure_processor_type<T: crate::StructureProcessorType>(
        &mut self,
        name: &str,
        ty: T,
    ) {
        self.add_structure_processor_type(name, Arc::new(ty));
    }
    /// Register processor condition type `name` (`enabled` or `mymod:enabled`) once at startup:
    /// the `if_true` of any `lithostitched:condition` processor (and the conditions inside its
    /// `all_of`, `any_of` and `not`) can then be `{"type": "mymod:enabled", ...}`, and `ty`
    /// decodes that object. Refused like
    /// [`register_structure_processor_type`](Self::register_structure_processor_type).
    pub fn register_processor_condition_type<T: crate::ProcessorConditionType>(
        &mut self,
        name: &str,
        ty: T,
    ) {
        self.add_processor_condition_type(name, Arc::new(ty));
    }
}

/// Registrar operations for structure processor and processor condition types.
pub trait StructureProcessorsRegistrar {
    /// Register structure processor type `name` with `ty`; mods reach it through
    /// `register_structure_processor_type`.
    ///
    /// On WebAssembly, worker calls run under the linked group's store lock and call budget.
    fn add_structure_processor_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::StructureProcessorType>,
    );
    /// Register processor condition type `name` with `ty`; mods reach it through
    /// `register_processor_condition_type`.
    ///
    /// On WebAssembly, worker calls run under the linked group's store lock and call budget.
    fn add_processor_condition_type(
        &mut self,
        name: &str,
        ty: Arc<dyn crate::ProcessorConditionType>,
    );
}
