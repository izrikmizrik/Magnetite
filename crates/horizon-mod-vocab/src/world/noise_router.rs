//! A mod's density function in place of one field of a level's noise router or aquifers, as
//! data a mod registers with
//! [`Registrar::declare_noise_router_wrapper`](crate::NoiseRoutersRegistrar::declare_noise_router_wrapper).

/// The noise router's and the aquifers' fields a wrapper may target.
const TARGETS: [&str; 14] = [
    "temperature",
    "vegetation",
    "continents",
    "erosion",
    "depth",
    "ridges",
    "chunk_surface_level",
    "final_density",
    "barrier",
    "exclusion",
    "fluid_level_floodedness",
    "fluid_level_spread",
    "lava",
    "surface_level",
];

/// Where a wrapper's function holds the field's own function.
pub const WRAPPED_MARKER: &str = "horizon:wrapped_marker";

/// A density function wrapped around one field of a level's noise settings: Lithostitched's
/// `wrapNoiseRouter`. Where `function` names `{"type": "horizon:wrapped_marker"}`, the field's
/// own function is used.
#[derive(Clone, Debug, PartialEq)]
// exhaustive: mods build it themselves as declare_noise_router_wrapper's wrapper
#[derive(horizon_mod_api_macros::Wire)]
pub struct NoiseRouterWrapper {
    /// The level (`minecraft:overworld`).
    pub dimension: String,
    /// The field: one of the noise router's (`final_density`, `depth`, ...) or the aquifers'
    /// (`fluid_level_floodedness`, `lava`, ...). A level whose settings lack it is left alone.
    pub target: String,
    /// The density function, as JSON text.
    pub function: String,
    /// Lower wrappers apply first, nearer the field's own function; Lithostitched's default is
    /// 1000.
    pub priority: i32,
}

impl NoiseRouterWrapper {
    /// The wrapper's shape: a namespaced level, a known target and a function that is JSON.
    pub fn check(&self) -> Result<(), NoiseRouterWrapperError> {
        if !self.dimension.contains(':') {
            return Err(NoiseRouterWrapperError::InvalidDimension);
        }
        if !TARGETS.contains(&self.target.as_str()) {
            return Err(NoiseRouterWrapperError::UnknownTarget);
        }
        serde_json::from_str::<serde_json::Value>(&self.function)
            .map_err(|_| NoiseRouterWrapperError::InvalidFunction)?;
        Ok(())
    }

    /// The worldgen modifier the game reads for it.
    pub fn json(&self) -> String {
        let function: serde_json::Value =
            serde_json::from_str(&self.function).unwrap_or(serde_json::Value::Null);
        serde_json::json!({
            "type": "horizon:wrap_noise_router",
            "levels": [self.dimension],
            "target": self.target,
            "priority": self.priority,
            "wrapper_function": function,
        })
        .to_string()
    }
}

/// Why a noise router wrapper was refused
/// ([`Registrar::declare_noise_router_wrapper`](crate::NoiseRoutersRegistrar::declare_noise_router_wrapper)).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum NoiseRouterWrapperError {
    /// The id is malformed or in a namespace the declaring mod does not own.
    InvalidId,
    /// A wrapper with the id was already declared.
    Duplicate,
    /// The level is not a namespaced id.
    InvalidDimension,
    /// The target is no field of the noise router or the aquifers.
    UnknownTarget,
    /// The function is not JSON.
    InvalidFunction,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapper() -> NoiseRouterWrapper {
        NoiseRouterWrapper {
            dimension: "minecraft:overworld".into(),
            target: "fluid_level_floodedness".into(),
            function: r#"{"type": "minecraft:range_choice", "input": "ruby:weight", "min_inclusive": 0.001, "max_exclusive": 64.0, "when_in_range": 0.0, "when_out_of_range": {"type": "horizon:wrapped_marker"}}"#.into(),
            priority: 1000,
        }
    }

    #[test]
    fn a_wrapper_needs_a_level_a_target_and_json() {
        assert_eq!(wrapper().check(), Ok(()));
        let json: serde_json::Value = serde_json::from_str(&wrapper().json()).unwrap();
        assert_eq!(json["levels"][0], "minecraft:overworld");
        assert_eq!(json["wrapper_function"]["when_out_of_range"]["type"], WRAPPED_MARKER);
        for (bad, error) in [
            (
                NoiseRouterWrapper {
                    dimension: "overworld".into(),
                    ..wrapper()
                },
                NoiseRouterWrapperError::InvalidDimension,
            ),
            (
                NoiseRouterWrapper {
                    target: "sea_level".into(),
                    ..wrapper()
                },
                NoiseRouterWrapperError::UnknownTarget,
            ),
            (
                NoiseRouterWrapper {
                    function: "{".into(),
                    ..wrapper()
                },
                NoiseRouterWrapperError::InvalidFunction,
            ),
        ] {
            assert_eq!(bad.check(), Err(error));
        }
    }
}
