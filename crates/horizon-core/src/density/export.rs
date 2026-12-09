//! Compiled samplers described for an evaluator outside this crate (a GPU).
//!
//! [`DensitySampler::export`] gives each sampler's kind and its own parameters,
//! with its inputs as the shared samplers they are (so an evaluator can tell a
//! shared input by its pointer). The values an exported graph has to give are
//! the ones `sample_volume` gives: the bulk arithmetic, not `sample_value`'s.
//! A sampler without an exported form (the default) keeps its whole graph on
//! the CPU.
use super::*;
use crate::noise::{NoiseStack, PerlinNoise, SmearedPerlinNoise};

/// One compiled sampler, its inputs left as samplers.
#[derive(Debug)]
pub enum Exported<'a> {
    Constant(f32),
    /// [`GradientSampler::compute`] on one axis.
    Gradient {
        axis: Axis,
        tiling: TilingMode,
        from: i32,
        to: i32,
        period: i32,
        value: f32,
        factor: f32,
    },
    Unary {
        input: &'a Arc<dyn DensitySampler>,
        operation: UnaryOp,
    },
    Binary {
        left: &'a Arc<dyn DensitySampler>,
        right: &'a Arc<dyn DensitySampler>,
        operation: BinaryOp,
    },
    /// Its input's values: a cache changes no value.
    Cache(&'a Arc<dyn DensitySampler>),
    Interpolated {
        input: &'a Arc<dyn DensitySampler>,
        cell_size: [i32; 3],
        inverse: [f32; 3],
    },
    Lerp {
        alpha: &'a Arc<dyn DensitySampler>,
        first: ExportedValue<'a>,
        second: ExportedValue<'a>,
    },
    RangeChoice {
        input: &'a Arc<dyn DensitySampler>,
        min_inclusive: f32,
        max_exclusive: f32,
        inside: &'a Arc<dyn DensitySampler>,
        outside: &'a Arc<dyn DensitySampler>,
    },
    IntervalSelect {
        input: &'a Arc<dyn DensitySampler>,
        thresholds: &'a [f32],
        branches: &'a [Arc<dyn DensitySampler>],
    },
    /// A noise's bulk volume: `0 + 1.0 * noise` added layer by layer.
    Noise {
        noise: &'a Arc<dyn Noise>,
        xz_scale: f64,
        y_scale: f64,
    },
    /// Vanilla's `shift_b`: the noise over a transposed plane, times four.
    ShiftB {
        noise: &'a Arc<dyn Noise>,
    },
    /// Shifted noise: per point, the noise's scalar `get3`.
    Shifted {
        noise: &'a Arc<dyn Noise>,
        xz_scale: f64,
        y_scale: f64,
        shift_x: &'a Arc<dyn DensitySampler>,
        shift_y: Option<&'a Arc<dyn DensitySampler>>,
        shift_z: &'a Arc<dyn DensitySampler>,
    },
    Slice {
        input: &'a Arc<dyn DensitySampler>,
        axes: SliceAxes,
    },
    Spline {
        spline: &'a CubicSpline,
        coordinates: &'a [Arc<dyn DensitySampler>],
    },
    /// A world field: the context's binding for it, else `fallback`.
    Field {
        field: WorldField,
        fallback: &'a Arc<dyn DensitySampler>,
    },
    /// The input, blended with an older world's terrain when the context has
    /// a non-empty blender.
    BlendDensity(&'a Arc<dyn DensitySampler>),
}

/// A lerp end: a literal or a sampler.
#[derive(Debug)]
pub enum ExportedValue<'a> {
    Constant(f32),
    Sampler(&'a Arc<dyn DensitySampler>),
}

impl DensityValue {
    pub(super) fn export(&self) -> ExportedValue<'_> {
        match self {
            Self::Constant(value) => ExportedValue::Constant(*value),
            Self::Sampler(sampler) => ExportedValue::Sampler(sampler),
        }
    }
}

/// A noise's layers, as an evaluator elsewhere has to compute them.
#[derive(Debug)]
pub enum ExportedNoise<'a> {
    Perlin(&'a PerlinNoise),
    Smeared(&'a SmearedPerlinNoise),
    Stack(&'a NoiseStack),
}

/// The exported form of a noise, if it has one: a plain or smeared Perlin
/// noise, or a stack of them.
pub fn export_noise(noise: &dyn Noise) -> Option<ExportedNoise<'_>> {
    if let Some(perlin) = noise.as_perlin() {
        return Some(ExportedNoise::Perlin(perlin));
    }
    if let Some(smeared) = noise.as_smeared() {
        return Some(ExportedNoise::Smeared(smeared));
    }
    noise.as_stack().map(ExportedNoise::Stack)
}

/// Whether the sampler context binds a world field, for an evaluator that
/// takes only unbound fields (their fallbacks) and no blender.
pub fn context_binds(context: &SamplerContext, field: WorldField) -> bool {
    context.fields.binds(field)
}

/// Whether the context blends with an older world's terrain.
pub fn context_blends(context: &SamplerContext) -> bool {
    context.fields.blends()
}

/// Whether the context changes how samplers evaluate (sparse previews or
/// reused planes), so an evaluator that knows only the dense block path differs.
pub fn context_is_plain(context: &SamplerContext) -> bool {
    !context.sparse && context.planes.is_none()
}
