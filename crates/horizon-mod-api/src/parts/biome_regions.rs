//! Biome-region registration and admission tests.
use super::*;

impl BiomeRegionsRegistrar for PartRegistrar {
    fn declare_biome_region(
        &mut self,
        path: &str,
        region: crate::BiomeRegion,
    ) -> Result<(), crate::BiomeRegionError> {
        let result = (|| {
            let id = self
                .owned_declaration_id(path)
                .map_err(|_| crate::BiomeRegionError::InvalidId)?;
            if self.biome_regions.iter().any(|d| d.id == id) {
                return Err(crate::BiomeRegionError::Duplicate);
            }
            region.check()?;
            self.biome_regions.push(BiomeRegionDeclaration {
                mod_id: self.mod_id.to_owned(),
                id,
                region,
                replacement: None,
            });
            Ok(())
        })();
        if let Err(error) = &result {
            self.refused.push(format!(
                "mod {} biome region {path:?}: {error:?}",
                self.mod_id
            ));
        }
        result
    }
    fn declare_biome_replacement(
        &mut self,
        path: &str,
        replacement: crate::BiomeReplacement,
    ) -> Result<(), crate::BiomeRegionError> {
        let result = (|| {
            let id = self
                .owned_declaration_id(path)
                .map_err(|_| crate::BiomeRegionError::InvalidId)?;
            if self.biome_regions.iter().any(|d| d.id == id) {
                return Err(crate::BiomeRegionError::Duplicate);
            }
            replacement.check()?;
            let mut replacement = replacement;
            replacement.group = replacement
                .group
                .map(|group| self.owned_declaration_id(&group))
                .transpose()
                .map_err(|_| crate::BiomeRegionError::InvalidId)?;
            // A forced placement takes no share: its saved weight is the least one.
            let weight = if replacement.replaces.is_empty() {
                1
            } else {
                replacement.weight
            };
            self.biome_regions.push(BiomeRegionDeclaration {
                mod_id: self.mod_id.to_owned(),
                id,
                region: crate::BiomeRegion::new(replacement.dimension.clone(), weight, Vec::new()),
                replacement: Some(replacement),
            });
            Ok(())
        })();
        if let Err(error) = &result {
            self.refused.push(format!(
                "mod {} biome replacement {path:?}: {error:?}",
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
    fn region(weight: u32) -> BiomeRegion {
        BiomeRegion {
            dimension: "minecraft:overworld".into(),
            weight,
            points: vec![BiomePoint {
                biome: "minecraft:plains".into(),
                temperature: (0.0, 0.0),
                humidity: (0.0, 0.0),
                continentalness: (0.0, 0.0),
                erosion: (0.0, 0.0),
                depth: (0.0, 0.0),
                weirdness: (0.0, 0.0),
                offset: 0.0,
            }],
        }
    }

    #[test]
    pub(crate) fn biome_region_declarations_validate_and_refuse_duplicates() {
        let mut registrar = super::PartRegistrar::new("ruby");
        registrar
            .declare_biome_region("highlands", region(5))
            .unwrap();
        // The same id twice is a duplicate, spelled bare or with the namespace.
        assert_eq!(
            registrar.declare_biome_region("ruby:highlands", region(5)),
            Err(BiomeRegionError::Duplicate)
        );
        // The id stays in the declaring mod's namespace and is well formed.
        assert_eq!(
            registrar.declare_biome_region("foreign:highlands", region(5)),
            Err(BiomeRegionError::InvalidId)
        );
        assert_eq!(
            registrar.declare_biome_region("High Lands", region(5)),
            Err(BiomeRegionError::InvalidId)
        );
        // The region itself is checked.
        assert_eq!(
            registrar.declare_biome_region("light", region(0)),
            Err(BiomeRegionError::InvalidWeight)
        );
        // The refusals name the mod; the good declaration stands.
        assert_eq!(registrar.biome_regions.len(), 1);
        assert_eq!(registrar.refused.len(), 4);
        assert!(
            registrar
                .refused
                .iter()
                .all(|refusal| refusal.contains("mod ruby"))
        );
    }

    /// Mods in either dispatch order install the same list, sorted by mod id, then region id.
    #[test]
    pub(crate) fn declared_regions_install_in_mod_then_id_order() {
        struct Regions(&'static [(&'static str, u32)]);
        #[mod_api::__subscriptions]
        impl Hooks for Regions {
            fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
                for &(path, weight) in self.0 {
                    r.declare_biome_region(path, region(weight)).unwrap();
                }
            }
        }
        let zeta: &'static [(&'static str, u32)] = &[("plateau", 1), ("canyon", 2)];
        let alpha: &'static [(&'static str, u32)] = &[("marsh", 3)];
        let expected = [
            ("alpha", "alpha:marsh", 3),
            ("zeta", "zeta:canyon", 2),
            ("zeta", "zeta:plateau", 1),
        ];
        for order in [
            [("zeta", zeta), ("alpha", alpha)],
            [("alpha", alpha), ("zeta", zeta)],
        ] {
            let mods = order.map(|(id, regions)| ModEntry::new(id, Box::new(Regions(regions))));
            crate::parts::tests::install_parts_fixture(&mods).unwrap();
            let installed: Vec<_> = crate::__private::biome_region_declarations()
                .iter()
                .map(|d| (d.mod_id.as_str(), d.id.as_str(), d.region.weight))
                .collect();
            assert_eq!(installed, expected);
        }
    }

    #[cfg(test)]
    fn replacement() -> BiomeReplacement {
        BiomeReplacement {
            dimension: "minecraft:overworld".into(),
            biome: "ruby:grassy_beach".into(),
            replaces: vec!["minecraft:beach".into()],
            weight: 50,
            group: Some("shores".into()),
            climate: [Some((-0.5, 0.5)), None, None, None, None, None],
            density: vec![("ruby:cells".into(), f64::MIN, 0.1)],
        }
    }

    /// A replacement shares the regions' ids, qualifies its group to the mod, and a forced one
    /// is saved at weight 1; a malformed one refuses the mod.
    #[test]
    pub(crate) fn biome_replacements_validate_and_share_the_regions_ids() {
        let mut registrar = super::PartRegistrar::new("ruby");
        registrar.declare_biome_region("highlands", region(5)).unwrap();
        assert_eq!(
            registrar.declare_biome_replacement("highlands", replacement()),
            Err(BiomeRegionError::Duplicate)
        );
        registrar
            .declare_biome_replacement("grassy_beach", replacement())
            .unwrap();
        let forced = BiomeReplacement {
            replaces: Vec::new(),
            weight: 0,
            group: None,
            ..replacement()
        };
        registrar.declare_biome_replacement("caves", forced).unwrap();
        let declared = &registrar.biome_regions;
        assert_eq!(declared[1].id, "ruby:grassy_beach");
        assert_eq!(declared[1].region.weight, 50);
        assert!(declared[1].region.points.is_empty());
        let saved = declared[1].replacement.as_ref().unwrap();
        assert_eq!(saved.group.as_deref(), Some("ruby:shores"));
        assert_eq!(declared[2].region.weight, 1);
        for bad in [
            BiomeReplacement {
                weight: 0,
                ..replacement()
            },
            BiomeReplacement {
                dimension: "minecraft:the_end".into(),
                ..replacement()
            },
            BiomeReplacement {
                climate: [Some((0.5, -0.5)), None, None, None, None, None],
                ..replacement()
            },
            BiomeReplacement {
                density: vec![("ruby:cells".into(), f64::NAN, 0.1)],
                ..replacement()
            },
            BiomeReplacement {
                group: Some("other:shores".into()),
                ..replacement()
            },
        ] {
            assert!(registrar.declare_biome_replacement("bad", bad).is_err());
        }
        assert_eq!(registrar.refused.len(), 6, "{:?}", registrar.refused);
    }
}
