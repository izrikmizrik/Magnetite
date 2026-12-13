//! Worker adapters for mods' structure processor and processor condition types (native and wasm
//! alike): the mods' `StructureProcessorType`s and `ProcessorConditionType`s as the engine's,
//! handed over before any world opens.
use super::native_feature_types::Context;
use horizon_world::registry::BlockStateId;
use horizon_world::worldgen::mod_features::ModWorldgenTarget;
use horizon_world::worldgen::mod_processors::{
    ModCondition, ModConditionType, ModConditionTypes, ModProcessedBlock, ModProcessor,
    ModProcessorType, ModProcessorTypes, install_mod_condition_types, install_mod_processor_types,
};
use mod_api::{ProcessedBlock, ProcessorConditionType, StructureProcessorType};
use std::sync::Arc;

struct ProcessorTypeAdapter {
    mod_id: &'static str,
    ty: Arc<dyn StructureProcessorType>,
}
impl ModProcessorType for ProcessorTypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<Arc<dyn ModProcessor>, String> {
        Ok(Arc::new(ProcessorAdapter(self.ty.decode(json)?)))
    }
}

/// The template block as the mod's, or an error naming a state the mods' table lacks.
fn to_api<T: ?Sized + ModWorldgenTarget>(
    context: &Context<'_, T>,
    block: &ModProcessedBlock,
) -> Result<ProcessedBlock, String> {
    Ok(ProcessedBlock {
        pos: block.pos,
        state: (context.worker.index.to_api(block.state))
            .map_err(|_| "a template block state mods cannot see")?,
        nbt: block.nbt.clone(),
    })
}

struct ProcessorAdapter(Arc<dyn mod_api::StructureProcessor>);
impl ModProcessor for ProcessorAdapter {
    fn process(
        &self,
        target: &mut dyn ModWorldgenTarget,
        piece: [i32; 3],
        block: ModProcessedBlock,
    ) -> Result<Option<ModProcessedBlock>, String> {
        let mut context = Context::new(target)?;
        let block = to_api(&context, &block)?;
        let Some(block) = self.0.process(&mut context, piece, block)? else {
            return Ok(None);
        };
        let state = (context.worker.index.to_engine(block.state))
            .map_err(|_| "a block state the world does not have")?;
        Ok(Some(ModProcessedBlock {
            pos: block.pos,
            state,
            nbt: block.nbt,
        }))
    }
}

struct ConditionTypeAdapter {
    mod_id: &'static str,
    ty: Arc<dyn ProcessorConditionType>,
}
impl ModConditionType for ConditionTypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<Arc<dyn ModCondition>, String> {
        Ok(Arc::new(ConditionAdapter(self.ty.decode(json)?)))
    }
}

struct ConditionAdapter(Arc<dyn mod_api::ProcessorCondition>);
impl ModCondition for ConditionAdapter {
    fn test(
        &self,
        target: &mut dyn ModWorldgenTarget,
        block: &ModProcessedBlock,
        location: BlockStateId,
    ) -> Result<bool, String> {
        let mut context = Context::new(target)?;
        let block = to_api(&context, block)?;
        let location = (context.worker.index.to_api(location))
            .map_err(|_| "a world block state mods cannot see")?;
        self.0.test(&mut context, block, location)
    }
}

fn installed_processor_types() -> ModProcessorTypes {
    mod_api::__private::structure_processor_type_declarations()
        .into_iter()
        .map(|(id, mod_id, ty)| {
            let adapter = ProcessorTypeAdapter { mod_id, ty };
            (id.to_owned(), Arc::new(adapter) as Arc<dyn ModProcessorType>)
        })
        .collect()
}

fn installed_condition_types() -> ModConditionTypes {
    mod_api::__private::processor_condition_type_declarations()
        .into_iter()
        .map(|(id, mod_id, ty)| {
            let adapter = ConditionTypeAdapter { mod_id, ty };
            (id.to_owned(), Arc::new(adapter) as Arc<dyn ModConditionType>)
        })
        .collect()
}

/// Hand the structure processor and processor condition types the mods registered to the
/// engine, before any world opens.
pub(in crate::game) fn install() {
    if install_mod_processor_types(installed_processor_types()).is_err() {
        log::warn!("Mod structure processor types already installed; keeping the first table");
    }
    if install_mod_condition_types(installed_condition_types()).is_err() {
        log::warn!("Mod processor condition types already installed; keeping the first table");
    }
}
