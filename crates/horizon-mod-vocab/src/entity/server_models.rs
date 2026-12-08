//! A server's 3D models on its entities: the `.glb` files the server offers Magnetite clients
//! (its `horizon-content/` folder), shown on an entity in place of or over its own model.

/// How a server's model sits on its entity.
#[derive(Clone, Debug, PartialEq)]
#[derive(horizon_mod_api_macros::Wire)]
pub struct EntityModelLook {
    /// The animation it plays, by its name in the file; none: the model at rest.
    pub animation: Option<String>,
    /// The animation starts again at its end; otherwise it holds its last pose.
    pub looped: bool,
    /// The entity's own model is not drawn.
    pub replaces: bool,
    /// Above 0, at most 64.
    pub scale: f32,
    /// Blocks, in the entity's turned space (y up, z where it faces), each at most 64 away.
    pub offset: [f32; 3],
}

impl Default for EntityModelLook {
    /// At rest, in place of the entity's own model, at its size.
    fn default() -> Self {
        Self {
            animation: None,
            looped: true,
            replaces: true,
            scale: 1.0,
            offset: [0.0; 3],
        }
    }
}

/// Why a server's model was not put on an entity.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum EntityModelError {
    /// The handle names no entity of this server now.
    NoSuchEntity,
    /// The server offers no model by that name (`server_models` lists them).
    NoSuchModel(String),
    /// The scale or the offset is outside what [`EntityModelLook`] allows.
    OutOfRange,
    /// Not on a server, or no world is open.
    Unavailable,
}

impl std::fmt::Display for EntityModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchEntity => f.write_str("no such entity on this server"),
            Self::NoSuchModel(name) => write!(f, "the server offers no model {name:?}"),
            Self::OutOfRange => f.write_str("the model's scale or offset is out of range"),
            Self::Unavailable => f.write_str("no server world to show models in"),
        }
    }
}

impl std::error::Error for EntityModelError {}

impl crate::NoBackend for EntityModelError {
    fn no_backend() -> Self {
        Self::Unavailable
    }
}
