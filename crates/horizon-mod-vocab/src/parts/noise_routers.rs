use super::*;
/// A noise router wrapper declared in code: its id (`mymod:inferno_dry`) and the wrapper. The game
/// applies the declared wrappers with the data packs' worldgen modifiers when the worldgen data
/// loads.
#[derive(Clone, Debug, PartialEq)]
// exhaustive: only registration builds it; the game reads it
#[derive(horizon_mod_api_macros::Wire)]
pub struct NoiseRouterWrapperDeclaration {
    /// The wrapper's id, in the declaring mod's namespace.
    pub id: String,
    /// The level, field, function and priority.
    pub wrapper: crate::NoiseRouterWrapper,
}

/// The noise router wrappers mods declared, in registration order (mods in dispatch order).
pub fn noise_router_wrapper_declarations() -> &'static [NoiseRouterWrapperDeclaration] {
    installed().map_or(&[], |installed| &installed.noise_router_wrappers)
}

/// Registrar operations for noise router wrappers.
pub trait NoiseRoutersRegistrar {
    /// Declare a noise router wrapper `path` (`inferno_dry` or `mymod:inferno_dry`): a density
    /// function in place of one field of a level's noise router or aquifers, holding the
    /// field's own function where it names `{"type": "horizon:wrapped_marker"}`
    /// ([`NoiseRouterWrapper`](crate::NoiseRouterWrapper)). Wrappers apply by priority, then
    /// id, each around what the earlier ones left, when the worldgen data loads. A level with
    /// no wrapper generates exactly as before.
    ///
    /// An id outside the mod's namespace or repeated, a level that is not namespaced, a target
    /// that is no field of the noise router or the aquifers, or a function that is not JSON
    /// refuses the mods, naming the mod. A function naming a density function the world lacks
    /// fails the world's load, naming the wrapper.
    fn declare_noise_router_wrapper(
        &mut self,
        path: &str,
        wrapper: crate::NoiseRouterWrapper,
    ) -> Result<(), crate::NoiseRouterWrapperError>;
}
