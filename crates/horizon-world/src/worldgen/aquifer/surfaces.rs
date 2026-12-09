//! The noise aquifer's surface levels shared between chunks.
//!
//! `surface_level` (a top surface search) depends on the column alone, but each
//! chunk's aquifer computes about 120 columns around it, of which 16 are its own:
//! the rest its neighbours computed already. A world's aquifers share them here.
//! A lossy cache: a slot holds one column and a newer one may replace it; a miss
//! only means computing the level again. Only chunks whose density reads nothing
//! but the seed (no blending, no beardifier) use it, so a level is the same
//! whichever chunk computed it.
use horizon_core::density::{DensitySampler, SamplerContext};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// A world's aquifer surface levels for code outside its chunks (a GPU's):
/// the `surface_level` sampler and the levels plain chunks share.
#[derive(Clone, Debug)]
pub struct AquiferSurfaces {
    pub(crate) sampler: Arc<dyn DensitySampler>,
    pub(crate) shared: Arc<SurfaceCache>,
}

impl AquiferSurfaces {
    /// The level at each column (block coordinates on the quart lattice), as a
    /// plain chunk's aquifer reads it; None if sampling fails.
    pub fn levels(&self, columns: &[[i32; 2]]) -> Option<Vec<i32>> {
        let mut context = SamplerContext::cached();
        columns
            .iter()
            .map(|&[x, z]| {
                if let Some(level) = self.shared.get(x, z) {
                    return Some(level);
                }
                let level = (self.sampler.sample_value(&mut context, [x, 0, z]).ok()? as f64)
                    .floor() as i32;
                self.shared.put(x, z, level);
                Some(level)
            })
            .collect()
    }
}

/// Bits of a quart coordinate kept: ±8,388,608 quarts, beyond the world border.
const COORDINATE_BITS: u32 = 24;
/// Bits of a level kept: -2048 to 2047, beyond any build height.
const LEVEL_BITS: u32 = 12;
const VALID: u64 = 1 << 63;

pub struct SurfaceCache {
    slots: Box<[AtomicU64]>,
    mask: usize,
}

impl std::fmt::Debug for SurfaceCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceCache")
            .field("slots", &self.slots.len())
            .finish()
    }
}

impl SurfaceCache {
    /// A cache of `1 << bits` columns, 8 bytes each.
    pub fn new(bits: u32) -> Self {
        let len = 1usize << bits;
        Self {
            slots: (0..len).map(|_| AtomicU64::new(0)).collect(),
            mask: len - 1,
        }
    }

    /// The column's key and slot; `x` and `z` are block coordinates on the
    /// quart lattice, as the aquifer quantizes them.
    fn locate(&self, x: i32, z: i32) -> Option<(u64, usize)> {
        let (qx, qz) = (x >> 2, z >> 2);
        let limit = 1 << (COORDINATE_BITS - 1);
        if !(-limit..limit).contains(&qx) || !(-limit..limit).contains(&qz) {
            return None;
        }
        let field = (1u64 << COORDINATE_BITS) - 1;
        let key = ((qx as u64 & field) << COORDINATE_BITS) | (qz as u64 & field);
        let hash = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Some((key, (hash >> 32) as usize & self.mask))
    }

    pub fn get(&self, x: i32, z: i32) -> Option<i32> {
        let (key, slot) = self.locate(x, z)?;
        let word = self.slots[slot].load(Ordering::Relaxed);
        if word & VALID == 0 || (word >> LEVEL_BITS) & ((1 << (2 * COORDINATE_BITS)) - 1) != key {
            return None;
        }
        let level = (word & ((1 << LEVEL_BITS) - 1)) as i32;
        Some(level << (32 - LEVEL_BITS) >> (32 - LEVEL_BITS))
    }

    pub fn put(&self, x: i32, z: i32, level: i32) {
        let half = 1 << (LEVEL_BITS - 1);
        if !(-half..half).contains(&level) {
            return;
        }
        let Some((key, slot)) = self.locate(x, z) else {
            return;
        };
        let word = VALID | (key << LEVEL_BITS) | (level as u64 & ((1 << LEVEL_BITS) - 1));
        self.slots[slot].store(word, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_levels_by_column() {
        let cache = SurfaceCache::new(10);
        assert_eq!(cache.get(0, 0), None);
        for (x, z, level) in [
            (0, 0, 63),
            (-4, -4, -1),
            (-29_999_984, 29_999_980, -2048),
            (8, -12, 2047),
        ] {
            cache.put(x, z, level);
            assert_eq!(cache.get(x, z), Some(level), "{x} {z}");
        }
        // Out of range levels aren't kept.
        cache.put(4, 4, 5000);
        assert_eq!(cache.get(4, 4), None);
        // Another column in the same slot replaces it, and doesn't read as it.
        let cache = SurfaceCache::new(0);
        cache.put(0, 0, 10);
        cache.put(4, 0, 20);
        assert_eq!(cache.get(0, 0), None);
        assert_eq!(cache.get(4, 0), Some(20));
    }
}
