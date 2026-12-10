//! Bit-exact world generation on a GPU.
//!
//! The CPU code in horizon-core and horizon-world is the reference: every GPU
//! path here must give the same bits, and a machine without a usable GPU runs
//! the CPU path. Backends are loaded from the driver at run time, so nothing
//! here needs a GPU to build or start. See docs/design/server-content-delivery.md §8.3.
pub mod aquifer;
pub mod build;
pub mod density;
pub mod hip;
pub mod light;
pub mod noise;

/// A GPU backend failed or is not available; the caller falls back to the CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuError(String);

impl GpuError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GpuError {}
