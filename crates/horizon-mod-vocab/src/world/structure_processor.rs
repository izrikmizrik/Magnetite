//! Structure processor types and processor condition types a mod registers: a
//! `{"processor_type": "modid:mossy", ...}` entry of any processor list (a data pack's, a
//! jigsaw pool element's, a structure's), or a `{"type": "modid:enabled", ...}` condition of
//! Lithostitched's `lithostitched:condition`, next to the built-in ones, as
//! [`register_structure_processor_type`](crate::Registrar::register_structure_processor_type) and
//! [`register_processor_condition_type`](crate::Registrar::register_processor_condition_type)
//! hand them over once at startup (NeoForge's `STRUCTURE_PROCESSOR` registry, Lithostitched's
//! processor condition registry).
//!
//! There is no `Host` here: structures place on the worldgen worker threads, so a type and what
//! it decodes keep no mutable state and see only the [`FeatureContext`] of one call. That context
//! reads the world and draws from the placement's random; its writes are refused (a processor
//! answers the block to place instead) and so are nested features.
use crate::wire::{Reader, Wire, WireError, Writer};
use crate::{BlockState, Compound, FeatureContext};
use std::sync::Arc;

crate::wire::wire_handlers::handler!(dyn StructureProcessorType, "StructureProcessorType");
crate::wire::wire_handlers::handler!(dyn StructureProcessor, "StructureProcessor");
crate::wire::wire_handlers::handler!(dyn ProcessorConditionType, "ProcessorConditionType");
crate::wire::wire_handlers::handler!(dyn ProcessorCondition, "ProcessorCondition");

/// One template block on its way into the world: vanilla's `StructureBlockInfo`.
#[derive(Clone, Debug, PartialEq)]
// exhaustive: mods build it themselves as process's answer
#[derive(horizon_mod_api_macros::Wire)]
pub struct ProcessedBlock {
    /// Where it goes, in world coordinates.
    pub pos: [i32; 3],
    /// Its state.
    pub state: BlockState,
    /// Its block entity data, if any.
    pub nbt: Option<Compound>,
}

/// A mod's structure processor type: vanilla's `StructureProcessorType` with its codec.
/// Implemented once, kept by the game.
pub trait StructureProcessorType: Send + Sync + 'static {
    /// The whole processor object (its `processor_type` field included) as JSON text, asked
    /// each time worldgen data loads. An `Err` refuses the processor list that names it, with
    /// the type's id and the message. Resolve block states once, in the first
    /// [`StructureProcessor::process`], never once per block.
    fn decode(&self, json: &str) -> Result<Arc<dyn StructureProcessor>, String>;
}

/// One decoded structure processor: vanilla's `StructureProcessor.processBlock`. It must be a
/// pure function of its config, the context's random and the blocks it reads: the same seed
/// gives the same world on every thread and machine.
pub trait StructureProcessor: Send + Sync + 'static {
    /// The block to place instead of `block`, or `None` to place nothing there; the next
    /// processor of the list gets the answer. `piece` is the position of the piece being placed.
    /// Draw only from the context's random: the placement's, seeded as vanilla's
    /// `StructurePlaceSettings.getRandom(block.pos)`. An `Err` fails the placement (the game
    /// logs it with the type's id) and is meant for a broken config.
    fn process(
        &self,
        context: &mut dyn FeatureContext,
        piece: [i32; 3],
        block: ProcessedBlock,
    ) -> Result<Option<ProcessedBlock>, String>;
}

/// A mod's processor condition type, for the `if_true` of `lithostitched:condition`.
pub trait ProcessorConditionType: Send + Sync + 'static {
    /// The whole condition object (its `type` field included) as JSON text, asked each time
    /// worldgen data loads. An `Err` refuses the processor list that names it.
    fn decode(&self, json: &str) -> Result<Arc<dyn ProcessorCondition>, String>;
}

/// One decoded processor condition.
pub trait ProcessorCondition: Send + Sync + 'static {
    /// Whether `block` (the template's, as the earlier processors left it) passes, where the
    /// world holds `location`. Draw only from the context's random: the condition's own, as
    /// `random_chance` draws. An `Err` fails the placement as a processor's does.
    fn test(
        &self,
        context: &mut dyn FeatureContext,
        block: ProcessedBlock,
        location: BlockState,
    ) -> Result<bool, String>;
}

/// A registered structure processor type.
pub(crate) struct StructureProcessorTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn StructureProcessorType>,
}

/// A registered processor condition type.
pub(crate) struct ProcessorConditionTypeInfo {
    pub(crate) id: Box<str>,
    pub(crate) mod_id: &'static str,
    pub(crate) ty: Arc<dyn ProcessorConditionType>,
}

/// Registered structure processor types for the hidden game integration boundary: each id, the
/// `[mod] id` of the mod that registered it, and its type.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn structure_processor_type_declarations()
-> Vec<(&'static str, &'static str, Arc<dyn StructureProcessorType>)> {
    crate::parts::installed_structure_processor_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}

/// Registered processor condition types for the hidden game integration boundary.
// hidden: the game's startup adapter reads the registered types; mods declare them through the registrar.
#[doc(hidden)]
pub fn processor_condition_type_declarations()
-> Vec<(&'static str, &'static str, Arc<dyn ProcessorConditionType>)> {
    crate::parts::installed_processor_condition_type_list()
        .iter()
        .map(|info| (&*info.id, info.mod_id, info.ty.clone()))
        .collect()
}
