//! Structure processor types and processor condition types a mod registers, handed over once at
//! startup and looked up when a processor list names one: `{"processor_type": "modid:mossy", ...}`
//! as a processor, or `{"type": "modid:enabled", ...}` as a condition of
//! `lithostitched:condition`. A decoded one runs where a built-in one would, on the template
//! block being placed, and like a mod's feature it keeps no mutable state: it reaches the world
//! only through the [`ModWorldgenTarget`] of one call, which reads but never writes.
//!
//! With no mod types installed nothing changes: the tables are empty, a built-in type never looks
//! at them, and an unknown type stays the decode error it was.
use super::{
    mod_features::ModWorldgenTarget,
    placement::{PlacementContext, PlacementQueryError},
    structure::processor::ProcessorRandom,
};
use crate::{
    heightmap::HeightmapType,
    registry::{BlockRegistry, BlockStateId},
};
use horizon_core::nbt::Compound;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// One template block as processors see it: where it goes, its state and its block entity data.
#[derive(Clone, Debug, PartialEq)]
pub struct ModProcessedBlock {
    pub pos: [i32; 3],
    pub state: BlockStateId,
    pub nbt: Option<Compound>,
}

/// A structure processor type's engine side, as the executable's adapter sees it.
pub trait ModProcessorType: Send + Sync {
    /// The `[mod] id` of the mod that registered it, which errors name.
    fn owner(&self) -> &str;
    /// One processor object, as JSON text; `Err` refuses the processor list that holds it.
    fn decode(&self, json: &str) -> Result<Arc<dyn ModProcessor>, String>;
}

/// A decoded mod processor: vanilla's `StructureProcessor.processBlock`. `piece` is the piece's
/// position; the answer is the block to place, or `None` to place nothing there.
pub trait ModProcessor: Send + Sync {
    fn process(
        &self,
        target: &mut dyn ModWorldgenTarget,
        piece: [i32; 3],
        block: ModProcessedBlock,
    ) -> Result<Option<ModProcessedBlock>, String>;
}

/// A processor condition type's engine side.
pub trait ModConditionType: Send + Sync {
    /// The `[mod] id` of the mod that registered it.
    fn owner(&self) -> &str;
    /// One condition object, as JSON text; `Err` refuses the processor list that holds it.
    fn decode(&self, json: &str) -> Result<Arc<dyn ModCondition>, String>;
}

/// A decoded mod condition: whether `block` (the template's) with `location` (the world's block
/// where it goes) passes.
pub trait ModCondition: Send + Sync {
    fn test(
        &self,
        target: &mut dyn ModWorldgenTarget,
        block: &ModProcessedBlock,
        location: BlockStateId,
    ) -> Result<bool, String>;
}

/// The installed processor types, `modid:mossy` → type.
pub type ModProcessorTypes = BTreeMap<String, Arc<dyn ModProcessorType>>;
/// The installed processor condition types, `modid:enabled` → type.
pub type ModConditionTypes = BTreeMap<String, Arc<dyn ModConditionType>>;

static MOD_PROCESSOR_TYPES: OnceLock<ModProcessorTypes> = OnceLock::new();
static MOD_CONDITION_TYPES: OnceLock<ModConditionTypes> = OnceLock::new();
static EMPTY_PROCESSORS: ModProcessorTypes = BTreeMap::new();
static EMPTY_CONDITIONS: ModConditionTypes = BTreeMap::new();

/// Install the process-wide processor type table once, before any world opens; a second
/// installation keeps the first.
pub fn install_mod_processor_types(types: ModProcessorTypes) -> Result<(), ModProcessorTypes> {
    MOD_PROCESSOR_TYPES.set(types)
}
/// The installed processor types: empty until the executable installs the mods'.
pub fn mod_processor_types() -> &'static ModProcessorTypes {
    MOD_PROCESSOR_TYPES.get().unwrap_or(&EMPTY_PROCESSORS)
}
/// Install the process-wide processor condition type table once.
pub fn install_mod_condition_types(types: ModConditionTypes) -> Result<(), ModConditionTypes> {
    MOD_CONDITION_TYPES.set(types)
}
/// The installed processor condition types.
pub fn mod_condition_types() -> &'static ModConditionTypes {
    MOD_CONDITION_TYPES.get().unwrap_or(&EMPTY_CONDITIONS)
}

/// A decoded mod processor in a processor list, with the id errors name.
#[derive(Clone)]
pub struct ModProcessorNode {
    pub(crate) id: String,
    pub(crate) processor: Arc<dyn ModProcessor>,
}
impl std::fmt::Debug for ModProcessorNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ModProcessor({})", self.id)
    }
}

/// A decoded mod condition in a `lithostitched:condition`, with the id errors name.
#[derive(Clone)]
pub struct ModConditionNode {
    pub(crate) id: String,
    pub(crate) condition: Arc<dyn ModCondition>,
}
impl std::fmt::Debug for ModConditionNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ModCondition({})", self.id)
    }
}

/// The decoded processor of a `processor_type` a mod registered, `None` for any other type.
pub(crate) fn decode_processor(
    kind: &str,
    value: &serde_json::Value,
) -> Option<Result<ModProcessorNode, super::DecodeError>> {
    let ty = mod_processor_types().get(kind)?;
    Some(
        (ty.decode(&value.to_string()))
            .map(|processor| ModProcessorNode {
                id: kind.to_owned(),
                processor,
            })
            .map_err(|message| refusal("processor", kind, ty.owner(), &message)),
    )
}

/// The decoded condition of a condition `type` a mod registered, `None` for any other type.
pub(crate) fn decode_condition(
    kind: &str,
    value: &serde_json::Value,
) -> Option<Result<ModConditionNode, super::DecodeError>> {
    let ty = mod_condition_types().get(kind)?;
    Some(
        (ty.decode(&value.to_string()))
            .map(|condition| ModConditionNode {
                id: kind.to_owned(),
                condition,
            })
            .map_err(|message| refusal("processor condition", kind, ty.owner(), &message)),
    )
}

fn refusal(what: &str, kind: &str, owner: &str, message: &str) -> super::DecodeError {
    super::DecodeError::Registry(format!("{what} {kind} of {owner}: {message}"))
}

/// The most a mod processor or condition may spend of a call's work budget.
const CALL_BUDGET: usize = 4096;

impl ModProcessorNode {
    /// Run the processor on `block`, drawing from `random` (the placement's for this block).
    pub(crate) fn process<W: PlacementContext>(
        &self,
        world: &mut W,
        random: &mut dyn ProcessorRandom,
        piece: [i32; 3],
        block: ModProcessedBlock,
    ) -> Result<Option<ModProcessedBlock>, PlacementQueryError> {
        let mut target = ProcessorTarget::new(world, random);
        let result = self.processor.process(&mut target, piece, block);
        target.finish(&self.id, result)
    }
}

impl ModConditionNode {
    /// Whether `block` with `location` passes, drawing from `random` (the condition's own).
    pub(crate) fn test<W: PlacementContext>(
        &self,
        world: &mut W,
        random: &mut dyn ProcessorRandom,
        block: &ModProcessedBlock,
        location: BlockStateId,
    ) -> Result<bool, PlacementQueryError> {
        let mut target = ProcessorTarget::new(world, random);
        let result = self.condition.test(&mut target, block, location);
        target.finish(&self.id, result)
    }
}

/// The world a mod processor or condition sees: the placement's reads, its random, and no writes
/// (processors answer the block to place instead). A world error is kept and ends the
/// placement once the mod returns, as a built-in processor's would.
struct ProcessorTarget<'a, W> {
    world: &'a mut W,
    random: &'a mut dyn ProcessorRandom,
    remaining: usize,
    error: Option<PlacementQueryError>,
}
impl<'a, W: PlacementContext> ProcessorTarget<'a, W> {
    fn new(world: &'a mut W, random: &'a mut dyn ProcessorRandom) -> Self {
        Self {
            world,
            random,
            remaining: CALL_BUDGET,
            error: None,
        }
    }
    fn keep<T>(&mut self, result: Result<T, PlacementQueryError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(PlacementQueryError::Unavailable) => None,
            Err(error) => {
                self.error.get_or_insert(error);
                None
            }
        }
    }
    fn finish<T>(self, id: &str, result: Result<T, String>) -> Result<T, PlacementQueryError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.remaining == 0 {
            return Err(PlacementQueryError::WorkLimit);
        }
        result.map_err(|message| PlacementQueryError::Failed(format!("{id}: {message}")))
    }
}
impl<W: PlacementContext> ModWorldgenTarget for ProcessorTarget<'_, W> {
    fn registry(&self) -> Option<&BlockRegistry> {
        self.world.block_registry()
    }
    fn next_int(&mut self, bound: i32) -> Option<i32> {
        (bound >= 1).then(|| self.random.int(bound))
    }
    fn next_long(&mut self) -> i64 {
        self.random.long()
    }
    fn next_float(&mut self) -> f32 {
        self.random.float()
    }
    fn next_double(&mut self) -> f64 {
        self.random.mod_double()
    }
    fn next_boolean(&mut self) -> bool {
        self.random.mod_boolean()
    }
    fn block(&mut self, position: [i32; 3]) -> Option<BlockStateId> {
        if !self.charge(1) {
            return None;
        }
        let state = self.world.block_state(position);
        self.keep(state)
    }
    fn set_block(&mut self, _: [i32; 3], _: BlockStateId, _: i32) -> bool {
        false
    }
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32> {
        let height = self.world.height(kind, x, z);
        self.keep(height)
    }
    fn min_y(&mut self) -> Option<i32> {
        let y = self.world.min_y();
        self.keep(y)
    }
    fn max_y(&mut self) -> Option<i32> {
        let y = self.world.max_y();
        self.keep(y)
    }
    fn sea_level(&mut self) -> Option<i32> {
        let level = self.world.sea_level();
        self.keep(level)
    }
    fn seed(&mut self) -> Option<i64> {
        let seed = self.world.world_seed();
        self.keep(seed)
    }
    fn biome_in(&mut self, _: usize, _: [i32; 3]) -> bool {
        false
    }
    fn block_matches_tag(&mut self, position: [i32; 3], tag: &str) -> bool {
        if !self.charge(1) {
            return false;
        }
        let matches = self.world.block_matches_tag(position, tag);
        self.keep(matches).unwrap_or(false)
    }
    fn sample_noise(&mut self, id: &str, at: [f64; 3]) -> Option<f64> {
        let value = self.world.sample_noise(id, at);
        self.keep(value)
    }
    fn sample_router(&mut self, field: &str, position: [i32; 3]) -> Option<f64> {
        let value = self.world.sample_router(field, position);
        self.keep(value)
    }
    fn structure_near(&mut self, position: [i32; 3], range: i32, structures: &[&str]) -> bool {
        let near = self.world.structure_near(position, range, structures);
        self.keep(near).unwrap_or(false)
    }
    fn place_feature(&mut self, _: usize, _: [i32; 3]) -> Result<bool, String> {
        Err("a structure processor places no features".into())
    }
    fn charge(&mut self, units: u32) -> bool {
        match self.remaining.checked_sub(units as usize) {
            Some(left) => {
                self.remaining = left;
                true
            }
            None => {
                self.remaining = 0;
                false
            }
        }
    }
}
