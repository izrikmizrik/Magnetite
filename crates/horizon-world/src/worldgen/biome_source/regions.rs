//! Weighted biome regions inside a multi-noise preset (Overworld, Nether): the layout a world
//! saved, which the region selector reads. Design: `docs/design/mod-api/mod-biome-regions.md`.
use crate::worldgen::climate::{IndexError, Parameter, ParameterPoint};

/// The salt of the region selector's random stream (`from_hash_of`), in selector version 1.
pub const REGION_SALT: &str = "horizon:biome_region";
/// The width of a region cell in quarts, in selector version 1.
pub const REGION_CELL: u32 = 128;
/// Vanilla's default weight, in selector version 1.
pub const VANILLA_REGION_WEIGHT: u32 = 10;
/// The selector version this build writes for a new world.
pub const REGION_SELECTOR_VERSION: u32 = 1;

/// How a world's regions are chosen. Read from the world's saved layout, never from the
/// constants above at generation time, so a later version can exist beside version 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorParams {
    /// Version 1 fixes the 3x3 neighbourhood; a different neighbourhood needs a new version.
    pub version: u32,
    /// Cell width in quarts.
    pub cell: u32,
    /// The name hashed into the selector's random stream.
    pub salt: String,
    /// Vanilla's region weight.
    pub vanilla_weight: u32,
}
impl SelectorParams {
    /// Version 1's parameters: what a new world records.
    pub fn current() -> Self {
        Self {
            version: REGION_SELECTOR_VERSION,
            cell: REGION_CELL,
            salt: REGION_SALT.to_owned(),
            vanilla_weight: VANILLA_REGION_WEIGHT,
        }
    }
}

/// One biome's climate point in a region, as a mod declared it (`BiomePoint`).
#[derive(Clone, Debug, PartialEq)]
pub struct RegionPoint {
    pub biome: String,
    /// Temperature, humidity, continentalness, erosion, depth, weirdness: `(min, max)`.
    pub intervals: [(f32, f32); 6],
    pub offset: f32,
}
impl RegionPoint {
    /// The point as the climate index stores it (`Climate.parameters`).
    pub fn parameter_point(&self) -> Result<ParameterPoint, IndexError> {
        let mut coordinates = [Parameter::new(0, 0); 6];
        for (coordinate, &(min, max)) in coordinates.iter_mut().zip(&self.intervals) {
            *coordinate = Parameter::span(min, max)?;
        }
        Ok(ParameterPoint {
            coordinates,
            offset: crate::worldgen::climate::quantize(self.offset),
        })
    }
}

/// The weight a replacement's target keeps against the replacements that name it, in
/// selector version 1.
pub const REPLACEMENT_TARGET_WEIGHT: u32 = 100;
/// The salt of the replacement picks' random stream, in selector version 1.
pub const REPLACEMENT_SALT: &str = "horizon:biome_replacement";

/// A region that replaces part of other biomes, or forces its biome where its ranges hold
/// (`BiomeReplacement`), in place of climate points.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutReplacement {
    pub biome: String,
    /// The biomes it takes part of; empty: forced wherever its ranges hold.
    pub targets: Vec<String>,
    /// Replacements sharing one share of their targets (`mymod:shores`); `None`: its own.
    pub group: Option<String>,
    /// Temperature, humidity, continentalness, erosion, depth, weirdness: `(min, max)`.
    pub climate: [Option<(f32, f32)>; 6],
    /// Density functions and the `(min, max)` their value must be in.
    pub density: Vec<(String, f64, f64)>,
}

/// A mod's region in a saved layout.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutRegion {
    /// The declaring mod's id.
    pub owner: String,
    /// The region's namespaced id.
    pub id: String,
    /// The weight the world uses (the mod's declared one only as the default at creation).
    pub weight: u32,
    pub points: Vec<RegionPoint>,
    /// The owner chose to resolve this region through vanilla's layout (its mod is missing):
    /// the region keeps its slot and weight, so the other regions' borders do not move.
    pub substituted: bool,
    /// A replacement's rule; its `points` are empty and it owns no slot of the region cells.
    pub replacement: Option<LayoutReplacement>,
}

/// One dimension's saved region layout: vanilla's region first, then the point regions of
/// `regions` in their saved (sorted) order, each owning cells by weight. Its replacements are
/// applied over the biome chosen there.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionLayout {
    pub selector: SelectorParams,
    pub regions: Vec<LayoutRegion>,
}

impl RegionLayout {
    /// The regions of climate points, which own the region cells, in saved order.
    pub fn point_regions(&self) -> impl Iterator<Item = &LayoutRegion> {
        self.regions.iter().filter(|r| r.replacement.is_none())
    }
    /// The density functions the replacements test, each once, in order.
    pub fn replacement_densities(&self) -> Vec<String> {
        let mut names = Vec::<String>::new();
        for region in &self.regions {
            for (name, _, _) in region.replacement.iter().flat_map(|r| &r.density) {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        names
    }
}
