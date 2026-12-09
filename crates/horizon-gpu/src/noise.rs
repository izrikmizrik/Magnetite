//! Perlin noise stacks on the GPU (stage 5a): `NoiseStack::get3` for many points.
use crate::{
    GpuError,
    hip::{Buffer, Hip, Module},
};
use horizon_core::noise::NoiseStack;
use std::{ffi::c_void, sync::Arc};

/// The HIP code objects built from kernels/noise.hip (empty without a HIP SDK).
static HIP_NOISE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/noise.hipfb"));

/// A [`NoiseStack`] of plain Perlin layers, flattened for upload.
#[derive(Clone, Debug, PartialEq)]
pub struct PerlinStack {
    /// 256 permutation bytes per layer.
    tables: Vec<u8>,
    /// Offset x, y, z and frequency per layer.
    layer_f64: Vec<f64>,
    amplitudes: Vec<f32>,
}

impl PerlinStack {
    /// `None` when a layer is not a plain Perlin noise.
    pub fn from_stack(stack: &NoiseStack) -> Option<Self> {
        let mut out = Self {
            tables: Vec::new(),
            layer_f64: Vec::new(),
            amplitudes: Vec::new(),
        };
        for layer in stack.layers() {
            let table = layer.noise.as_perlin()?.table();
            out.tables.extend_from_slice(table.permutations());
            out.layer_f64.extend_from_slice(table.offsets());
            out.layer_f64.push(layer.frequency);
            out.amplitudes.push(layer.amplitude);
        }
        Some(out)
    }
    pub fn layer_count(&self) -> usize {
        self.amplitudes.len()
    }
}

/// [`PerlinStack`] sampling on an AMD GPU.
pub struct HipNoise {
    hip: Arc<Hip>,
    module: Module,
}

/// A stack's tables in device memory, uploaded once.
pub struct HipStack {
    tables: Buffer,
    layer_f64: Buffer,
    amplitudes: Buffer,
    layers: i32,
}

const BLOCK: u32 = 256;

impl HipNoise {
    pub fn new(hip: Arc<Hip>) -> Result<Self, GpuError> {
        let module = hip.load_module(HIP_NOISE)?;
        // Fail now, not at the first sample, when the device's architecture is missing.
        module.function("perlin_stack_get3")?;
        Ok(Self { hip, module })
    }

    pub fn hip(&self) -> &Arc<Hip> {
        &self.hip
    }

    pub fn upload(&self, stack: &PerlinStack) -> Result<HipStack, GpuError> {
        Ok(HipStack {
            tables: self.hip.upload(&stack.tables)?,
            layer_f64: self.hip.upload(&stack.layer_f64)?,
            amplitudes: self.hip.upload(&stack.amplitudes)?,
            layers: stack.layer_count() as i32,
        })
    }

    /// `NoiseStack::get3` at each point.
    pub fn get3(&self, stack: &HipStack, points: &[[f64; 3]]) -> Result<Vec<f32>, GpuError> {
        let count = i32::try_from(points.len()).map_err(|_| GpuError::new("too many points"))?;
        let points_buffer = self.hip.upload(points)?;
        let out_buffer = self.hip.alloc(points.len() * 4)?;
        let function = self.module.function("perlin_stack_get3")?;
        let mut tables = stack.tables.device_ptr();
        let mut layer_f64 = stack.layer_f64.device_ptr();
        let mut amplitudes = stack.amplitudes.device_ptr();
        let mut layers = stack.layers;
        let mut points_ptr = points_buffer.device_ptr();
        let mut out_ptr = out_buffer.device_ptr();
        let mut count_arg = count;
        let mut args: [*mut c_void; 7] = [
            (&raw mut tables).cast(),
            (&raw mut layer_f64).cast(),
            (&raw mut amplitudes).cast(),
            (&raw mut layers).cast(),
            (&raw mut points_ptr).cast(),
            (&raw mut out_ptr).cast(),
            (&raw mut count_arg).cast(),
        ];
        if count > 0 {
            // SAFETY: the arguments match perlin_stack_get3's parameters and
            // every buffer outlives the launch, which waits for the kernel.
            unsafe { function.launch(points.len(), BLOCK, &mut args)? };
        }
        let mut out = vec![0.0_f32; points.len()];
        out_buffer.read(&mut out)?;
        Ok(out)
    }
}

/// The CPU reference: `NoiseStack::get3` at each point.
pub fn get3_cpu(stack: &NoiseStack, points: &[[f64; 3]]) -> Vec<f32> {
    use horizon_core::noise::Noise;
    points
        .iter()
        .map(|&[x, y, z]| stack.get3(x, y, z))
        .collect()
}
