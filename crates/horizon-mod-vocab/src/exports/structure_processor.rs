pub use world::structure_processor::{
    ProcessedBlock, ProcessorCondition, ProcessorConditionType, StructureProcessor,
    StructureProcessorType,
};
mod __private {
    /// The structure processor and processor condition types the mods registered, for the
    /// executable to hand to the engine before any world opens.
    pub use crate::world::structure_processor::{
        processor_condition_type_declarations, structure_processor_type_declarations,
    };
}
