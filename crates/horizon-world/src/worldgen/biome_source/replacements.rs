//! A world's biome replacements (`BiomeReplacement`): over the biome the regions chose, part of a
//! target biome taken by a mod's biome, or a mod's biome forced where its climate and density
//! ranges hold. Design: `docs/design/mod-api/mod-biome-regions.md`.
//!
//! The share of a target is picked per area from jittered cells, as the regions are, on a
//! stream of its own (`REPLACEMENT_SALT`): the area's pick, scaled to the target's total weight
//! (the target's own `REPLACEMENT_TARGET_WEIGHT` and each group naming it), chooses the target
//! or one group. Then the group's replacements, in saved order, take the area where their
//! ranges hold. Forced replacements come last: the first whose ranges hold wins.
use super::{
    region_selector::RegionSelector,
    regions::{REPLACEMENT_SALT, REPLACEMENT_TARGET_WEIGHT, RegionLayout},
};
use crate::worldgen::climate::{TargetPoint, quantize};
use horizon_core::{
    density::{DensitySampler, SamplerContext},
    random::{PositionalRandom, RandomSource},
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The pick range of a replacement cell; a target's total weight scales into it.
const PICK_RANGE: i32 = 1 << 30;

/// One replacement's rule, its ranges quantized as the climate is.
#[derive(Debug)]
struct Rule {
    biome: String,
    climate: [Option<(i64, i64)>; 6],
    /// Index into the density samplers, and the range.
    density: Vec<(usize, f64, f64)>,
}

/// One group competing for a target: its weight and its rules in saved order.
#[derive(Debug)]
struct Share {
    weight: u32,
    rules: Vec<usize>,
}

/// A layout's replacements, ready to apply.
pub struct Replacements {
    rules: Vec<Rule>,
    /// Per target biome, the groups naming it in saved order, and their total weight with the
    /// target's own.
    targets: HashMap<String, (Vec<Share>, u32)>,
    forced: Vec<usize>,
    densities: Vec<Arc<dyn DensitySampler>>,
    picker: RegionSelector,
}
impl std::fmt::Debug for Replacements {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Replacements")
            .field("rules", &self.rules)
            .field("forced", &self.forced)
            .finish_non_exhaustive()
    }
}

/// Why a layout's replacements cannot run.
#[derive(Debug)]
pub enum ReplacementError {
    /// A density function the world's data does not have.
    UnknownDensity(String),
}
impl std::fmt::Display for ReplacementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownDensity(name) => {
                write!(f, "biome replacement density function {name} is unknown")
            }
        }
    }
}
impl std::error::Error for ReplacementError {}

impl Replacements {
    /// The layout's replacements that are not substituted, or `None` without any. `densities`
    /// holds a sampler for each of [`RegionLayout::replacement_densities`].
    pub fn new<P>(
        layout: &RegionLayout,
        densities: &BTreeMap<String, Arc<dyn DensitySampler>>,
        root: &P,
    ) -> Result<Option<Self>, ReplacementError>
    where
        P: PositionalRandom,
        <P::Source as RandomSource>::Positional: Send + Sync + 'static,
    {
        let mut rules = Vec::new();
        let mut samplers = Vec::<Arc<dyn DensitySampler>>::new();
        let mut names = Vec::<&str>::new();
        let mut forced = Vec::new();
        // Per target, its groups by key in first-seen (saved) order.
        let mut targets = HashMap::<String, Vec<(String, Share)>>::new();
        for region in &layout.regions {
            let Some(replacement) = &region.replacement else {
                continue;
            };
            if region.substituted {
                continue;
            }
            let mut density = Vec::new();
            for (name, min, max) in &replacement.density {
                let index = match names.iter().position(|n| *n == name.as_str()) {
                    Some(index) => index,
                    None => {
                        let sampler = densities
                            .get(name)
                            .ok_or_else(|| ReplacementError::UnknownDensity(name.clone()))?;
                        names.push(name);
                        samplers.push(sampler.clone());
                        samplers.len() - 1
                    }
                };
                density.push((index, *min, *max));
            }
            let index = rules.len();
            rules.push(Rule {
                biome: replacement.biome.clone(),
                climate: replacement
                    .climate
                    .map(|range| range.map(|(min, max)| (quantize(min), quantize(max)))),
                density,
            });
            if replacement.targets.is_empty() {
                forced.push(index);
                continue;
            }
            let key = replacement
                .group
                .clone()
                .unwrap_or_else(|| region.id.clone());
            for target in &replacement.targets {
                let shares = targets.entry(target.clone()).or_default();
                match shares.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, share)) => {
                        share.weight = share.weight.max(region.weight);
                        share.rules.push(index);
                    }
                    None => shares.push((
                        key.clone(),
                        Share {
                            weight: region.weight,
                            rules: vec![index],
                        },
                    )),
                }
            }
        }
        if rules.is_empty() {
            return Ok(None);
        }
        let targets = targets
            .into_iter()
            .map(|(target, shares)| {
                let shares: Vec<Share> = shares.into_iter().map(|(_, share)| share).collect();
                let total =
                    REPLACEMENT_TARGET_WEIGHT + shares.iter().map(|s| s.weight).sum::<u32>();
                (target, (shares, total))
            })
            .collect();
        Ok(Some(Self {
            rules,
            targets,
            forced,
            densities: samplers,
            picker: RegionSelector::with_ends(
                layout.selector.cell,
                REPLACEMENT_SALT,
                vec![PICK_RANGE],
                root,
            ),
        }))
    }
    /// The biomes the replacements place.
    pub fn biomes(&self) -> impl Iterator<Item = &str> {
        self.rules.iter().map(|rule| rule.biome.as_str())
    }
    /// The biome at `quart` in place of `chosen`: `climate` gives the climate there when a
    /// rule asks; density functions sample with `context`.
    pub fn apply<'s>(
        &'s self,
        chosen: &'s str,
        quart: [i32; 3],
        climate: &mut dyn FnMut() -> Option<TargetPoint>,
        context: &mut SamplerContext,
    ) -> &'s str {
        let mut point = None;
        let mut holds = |rule: &Rule| -> bool {
            if rule.climate.iter().any(Option::is_some) {
                if point.is_none() {
                    point = Some(climate());
                }
                let Some(Some(point)) = point else {
                    return false;
                };
                let values = [
                    point.temperature,
                    point.humidity,
                    point.continentalness,
                    point.erosion,
                    point.depth,
                    point.weirdness,
                ];
                if rule.climate.iter().zip(values).any(|(range, value)| {
                    range.is_some_and(|(min, max)| value < min || value > max)
                }) {
                    return false;
                }
            }
            let position = quart.map(|c| c.wrapping_shl(2));
            rule.density.iter().all(|&(index, min, max)| {
                self.densities[index]
                    .sample_value(context, position)
                    .is_ok_and(|value| f64::from(value) >= min && f64::from(value) <= max)
            })
        };
        let mut biome = chosen;
        if let Some((shares, total)) = self.targets.get(chosen) {
            let pick = self.picker.owner_pick(quart[0], quart[2]);
            let scaled = (i64::from(pick) * i64::from(*total) / i64::from(PICK_RANGE)) as u32;
            if let Some(slot) = scaled.checked_sub(REPLACEMENT_TARGET_WEIGHT) {
                let mut end = 0;
                if let Some(share) = shares.iter().find(|share| {
                    end += share.weight;
                    slot < end
                }) && let Some(&rule) =
                    share.rules.iter().find(|&&rule| holds(&self.rules[rule]))
                {
                    biome = &self.rules[rule].biome;
                }
            }
        }
        if let Some(&rule) = self.forced.iter().find(|&&rule| holds(&self.rules[rule])) {
            biome = &self.rules[rule].biome;
        }
        biome
    }
}
