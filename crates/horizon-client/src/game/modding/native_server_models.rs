//! `ServerModelsServerHost`: a server mod shows one of the server's `.glb` models on an entity
//! (docs/design/server-content-delivery.md §5). The entity's model is kept with the level's
//! entity memory (`EntityMemory::models`) and goes to Magnetite clients with the entity's
//! tracking (`EntityState::model`, `horizon:model_entity`).
use super::Game;
use horizon_protocol::{content_delivery::Kind, model_entity::Shown};
use mod_api::{EntityModelError, EntityModelLook, EntityRef};
use std::sync::Arc;

impl Game<'_> {
    pub(in crate::game) fn server_models(&self) -> Vec<String> {
        let Some(catalog) = self.lan.as_ref().and_then(|l| l.hub.lan.shared.content()) else {
            return Vec::new();
        };
        catalog
            .offer
            .items
            .iter()
            .filter(|i| i.kind == Kind::Model)
            .map(|i| i.name.clone())
            .collect()
    }

    /// The entity a server mod's handle names, for a model.
    fn model_entity(&self, entity: EntityRef) -> Result<u32, EntityModelError> {
        if !self.is_logical_server() {
            return Err(EntityModelError::Unavailable);
        }
        self.native_entity_target(entity)
            .map(|_| entity.id())
            .ok_or(EntityModelError::NoSuchEntity)
    }

    pub(in crate::game) fn show_entity_model(
        &mut self,
        entity: EntityRef,
        model: &str,
        look: EntityModelLook,
    ) -> Result<(), EntityModelError> {
        let id = self.model_entity(entity)?;
        if !self.server_models().iter().any(|m| m == model) {
            return Err(EntityModelError::NoSuchModel(model.to_owned()));
        }
        let EntityModelLook {
            animation,
            looped,
            replaces,
            scale,
            offset,
        } = look;
        if !(scale.is_finite() && scale > 0.0 && scale <= 64.0)
            || offset.iter().any(|v| !v.is_finite() || v.abs() > 64.0)
        {
            return Err(EntityModelError::OutOfRange);
        }
        let shown = Shown {
            entity: id as i32,
            model: model.to_owned(),
            animation,
            looped,
            replaces,
            scale,
            offset,
        };
        self.persist.show_model(id, Arc::new(shown));
        Ok(())
    }

    pub(in crate::game) fn hide_entity_model(
        &mut self,
        entity: EntityRef,
    ) -> Result<(), EntityModelError> {
        let id = self.model_entity(entity)?;
        self.persist.hide_model(id);
        Ok(())
    }
}
