//! A server's 3D models on its entities, reached by server mods.
#![allow(unused_variables)]
use crate::*;

/// The `.glb` models the server offers Magnetite clients (its `horizon-content/` folder), shown
/// on entities. Clients that aren't Magnetite's see the entities as they are.
#[horizon_mod_api_macros::host_area]
pub trait ServerModelsServerHost {
    /// Side: server.
    /// The models this server offers, by the names [`ServerModelsServerHost::show_entity_model`]
    /// takes: the `.glb` files' names in its `horizon-content/` folder.
    #[access(WorldOnly)]
    fn server_models(&self) -> Vec<String>;
    /// Side: server.
    /// Shows the model `model` on `entity`, as `look` says: every Magnetite client that sees the
    /// entity now or later draws it, the animation starting when the client is told. Showing
    /// again replaces the look and starts the animation over. Kept while the entity is loaded,
    /// not saved with it.
    #[access(WorldOnly)]
    fn show_entity_model(
        &mut self,
        entity: EntityRef,
        model: &str,
        look: EntityModelLook,
    ) -> Result<(), EntityModelError>;
    /// Side: server.
    /// Takes the server's model off `entity`: its own model is drawn again. Nothing happens
    /// when it has none.
    #[access(WorldOnly)]
    fn hide_entity_model(&mut self, entity: EntityRef) -> Result<(), EntityModelError>;
}
