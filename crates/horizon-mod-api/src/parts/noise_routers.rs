//! Noise router wrapper registration and admission tests.
use super::*;

impl NoiseRoutersRegistrar for PartRegistrar {
    fn declare_noise_router_wrapper(
        &mut self,
        path: &str,
        wrapper: crate::NoiseRouterWrapper,
    ) -> Result<(), crate::NoiseRouterWrapperError> {
        let result = (|| {
            let id = self
                .owned_declaration_id(path)
                .map_err(|_| crate::NoiseRouterWrapperError::InvalidId)?;
            if self.noise_router_wrappers.iter().any(|d| d.id == id) {
                return Err(crate::NoiseRouterWrapperError::Duplicate);
            }
            wrapper.check()?;
            self.noise_router_wrappers
                .push(NoiseRouterWrapperDeclaration { id, wrapper });
            Ok(())
        })();
        if let Err(error) = &result {
            self.refused.push(format!(
                "mod {} noise router wrapper {path:?}: {error:?}",
                self.mod_id
            ));
        }
        result
    }
}

/// Fixtures that tests of other crates use to install Parts.
#[cfg(any(test, feature = "testing"))]
pub mod tests {
    #[cfg(test)]
    use crate::*;

    #[cfg(test)]
    fn wrapper() -> NoiseRouterWrapper {
        NoiseRouterWrapper {
            dimension: "minecraft:overworld".into(),
            target: "final_density".into(),
            function: r#"{"type": "minecraft:abs", "argument": {"type": "horizon:wrapped_marker"}}"#
                .into(),
            priority: 1000,
        }
    }

    /// A wrapper is qualified to its mod; a repeated id, a foreign one and a malformed wrapper
    /// refuse the mod.
    #[test]
    pub(crate) fn noise_router_wrappers_validate_and_refuse_duplicates() {
        let mut registrar = super::PartRegistrar::new("ruby");
        registrar
            .declare_noise_router_wrapper("caves", wrapper())
            .unwrap();
        assert_eq!(registrar.noise_router_wrappers[0].id, "ruby:caves");
        assert_eq!(
            registrar.declare_noise_router_wrapper("ruby:caves", wrapper()),
            Err(NoiseRouterWrapperError::Duplicate)
        );
        assert_eq!(
            registrar.declare_noise_router_wrapper("foreign:caves", wrapper()),
            Err(NoiseRouterWrapperError::InvalidId)
        );
        assert_eq!(
            registrar.declare_noise_router_wrapper(
                "bad",
                NoiseRouterWrapper {
                    target: "sea_level".into(),
                    ..wrapper()
                }
            ),
            Err(NoiseRouterWrapperError::UnknownTarget)
        );
        assert_eq!(registrar.noise_router_wrappers.len(), 1);
        assert_eq!(registrar.refused.len(), 3);
    }
}
