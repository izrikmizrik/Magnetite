//! The world's seeded noises and noise router fields at a point, for mods' features and
//! placement modifiers (Lithostitched's `noise_slope` and `sample_noise_router`). The chunk
//! generator hands them to decoration; nothing vanilla reads them.
use super::router::{RouterField, RouterSamplers};
use horizon_core::{
    density::{DensitySampler, SamplerContext},
    noise::Noise,
};
use std::{collections::BTreeMap, sync::Arc};

/// Point samples of one dimension's noises and router.
pub trait WorldNoise: Send + Sync {
    /// The noise `id` (a `worldgen/noise` entry, as `RandomState.getOrCreateNoise` seeds it) at
    /// `(x, y, z)`; `None` for an id the world lacks.
    fn noise(&self, id: &str, at: [f64; 3]) -> Option<f64>;
    /// The noise router field `field` (`"temperature"`, `"vegetation"`, `"continents"`,
    /// `"erosion"`, `"depth"`, `"ridges"`, `"final_density"`; `minecraft:` allowed) at the block
    /// `pos`; `None` for a field the world does not sample.
    fn router(&self, field: &str, pos: [i32; 3]) -> Option<f64>;
}

/// A noise generator's own noises and router.
pub struct SeededNoise {
    noises: BTreeMap<String, Arc<dyn Noise>>,
    router: [Arc<dyn DensitySampler>; 8],
}
impl SeededNoise {
    pub fn new(noises: &BTreeMap<String, Arc<dyn Noise>>, router: &RouterSamplers) -> Self {
        Self {
            noises: noises.clone(),
            router: RouterField::ALL.map(|field| router.get(field).clone()),
        }
    }
}
impl WorldNoise for SeededNoise {
    fn noise(&self, id: &str, [x, y, z]: [f64; 3]) -> Option<f64> {
        let noise = match self.noises.get(id) {
            Some(noise) => noise,
            None if !id.contains(':') => self.noises.get(&format!("minecraft:{id}"))?,
            None => return None,
        };
        Some(f64::from(noise.get3(x, y, z)))
    }
    fn router(&self, field: &str, pos: [i32; 3]) -> Option<f64> {
        let field = field.strip_prefix("minecraft:").unwrap_or(field);
        let field = RouterField::ALL.into_iter().find(|f| f.name() == field)?;
        let mut context = SamplerContext::cached();
        (self.router[field as usize].sample_value(&mut context, pos))
            .ok()
            .map(f64::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Ramp;
    impl Noise for Ramp {
        fn range(&self) -> Result<[f32; 2], horizon_core::noise::NanRange> {
            Ok([-1.0, 1.0])
        }
        fn get2(&self, x: f64, _: f64) -> f32 {
            x as f32
        }
        fn get3(&self, x: f64, y: f64, z: f64) -> f32 {
            (x + 10.0 * y + 100.0 * z) as f32
        }
    }

    #[test]
    fn noises_answer_by_id_and_unknown_ids_answer_none() {
        let noise = SeededNoise {
            noises: BTreeMap::from([("a:ramp".to_owned(), Arc::new(Ramp) as Arc<dyn Noise>)]),
            router: std::array::from_fn(|_| {
                Arc::new(horizon_core::density::ConstantSampler(0.25)) as Arc<dyn DensitySampler>
            }),
        };
        assert_eq!(noise.noise("a:ramp", [1.0, 2.0, 3.0]), Some(321.0));
        assert_eq!(noise.noise("a:none", [0.0; 3]), None);
        assert_eq!(noise.router("temperature", [0, 0, 0]), Some(0.25));
        assert_eq!(noise.router("minecraft:depth", [0, 0, 0]), Some(0.25));
        assert_eq!(noise.router("barrier", [0, 0, 0]), None);
    }
}
