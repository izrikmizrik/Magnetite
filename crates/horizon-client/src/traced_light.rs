//! A world's piece as the traced light sees it (`horizon_gpu::light`): which cells stop light and their
//! colour, and where its lights glow. A server works out a piece's light from this and sends its clients
//! the result; vanilla's light is not changed (docs/design/server-content-delivery.md §8.5).
//!
//! Where a light glows (the user's rule): a lantern, a torch and other small lights are one point, at the
//! part that glows (a lantern's middle, a torch's tip); a full glowing block (glowstone, a sea lantern,
//! lava) glows from the middle of each of its faces that is open, none against a solid block.

use horizon_gpu::light::{Lit, Ray, STEP, Source, UNIT, Volume, trace_cpu};
use std::sync::OnceLock;

/// What a server needs of the tracer besides the scene.
pub use horizon_gpu::light::{level, rays, sky_at, smooth, tint};

/// What the light needs of one block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// A full block that stops light.
    pub solid: bool,
    /// Its colour (a bounce off it takes it on).
    pub color: [u8; 3],
    /// How bright it glows, vanilla's 0 to 15.
    pub emission: u8,
    /// Where in its block it glows, if it is a small light: in 1/16 of a block from its corner.
    pub glow_at: Option<[u8; 3]>,
}

impl Cell {
    pub const AIR: Cell = Cell {
        solid: false,
        color: [0; 3],
        emission: 0,
        glow_at: None,
    };
}

/// Energy a light of emission 15 gives each ray (others in proportion).
pub const FULL_SOURCE: u32 = 1 << 20;

/// Where a small light of this name glows in its block, in 1/16 of a block: a torch's tip, a candle's
/// wick, anything else's middle.
pub fn glow_point(name: &str) -> [u8; 3] {
    if name.ends_with("wall_torch") {
        [8, 13, 8]
    } else if name.ends_with("torch") {
        [8, 10, 8]
    } else if name.contains("candle") {
        [8, 9, 8]
    } else {
        [8, 8, 8]
    }
}

/// The volume of `size` cells at `origin` and its lights, from `cell_at` (world coordinates).
pub fn scene(
    origin: [i32; 3],
    size: [i32; 3],
    cell_at: &dyn Fn([i32; 3]) -> Cell,
) -> (Volume, Vec<Source>) {
    let mut volume = Volume::new(size);
    let mut sources = Vec::new();
    for y in 0..size[1] {
        for z in 0..size[2] {
            for x in 0..size[0] {
                let world = [origin[0] + x, origin[1] + y, origin[2] + z];
                let c = cell_at(world);
                if c.solid {
                    volume.set([x, y, z], c.color);
                }
                if c.emission == 0 {
                    continue;
                }
                let energy = FULL_SOURCE * u32::from(c.emission) / 15;
                let reach = u32::from(c.emission);
                let color = glow_color(c.color);
                let corner = [x * UNIT, y * UNIT, z * UNIT];
                if c.solid {
                    // Each open face's middle, a hair out of the block.
                    for (dx, dy, dz) in [
                        (1, 0, 0),
                        (-1, 0, 0),
                        (0, 1, 0),
                        (0, -1, 0),
                        (0, 0, 1),
                        (0, 0, -1),
                    ] {
                        if cell_at([world[0] + dx, world[1] + dy, world[2] + dz]).solid {
                            continue;
                        }
                        let out = |d: i32| UNIT / 2 + d * (UNIT / 2 + UNIT / 64);
                        sources.push(Source {
                            at: [
                                corner[0] + out(dx),
                                corner[1] + out(dy),
                                corner[2] + out(dz),
                            ],
                            energy,
                            reach,
                            color,
                        });
                    }
                } else {
                    let g = c
                        .glow_at
                        .unwrap_or([8, 8, 8])
                        .map(|v| i32::from(v) * UNIT / 16);
                    sources.push(Source {
                        at: [corner[0] + g[0], corner[1] + g[1], corner[2] + g[2]],
                        energy,
                        reach,
                        color,
                    });
                }
            }
        }
    }
    (volume, sources)
}

/// The colour a light gives off: its block's own, brightest channel full (a torch's warm yellow, a sea
/// lantern's cyan); white for a block with no colour.
pub fn glow_color(c: [u8; 3]) -> [u8; 3] {
    let top = c.iter().copied().max().unwrap_or(0);
    if top == 0 {
        return [255; 3];
    }
    c.map(|v| (u32::from(v) * 255 / u32::from(top)) as u8)
}

/// The light kernel, opened once: on with `HORIZON_GPU` (as the terrain's), None without a HIP device.
static GPU: OnceLock<Option<horizon_gpu::light::HipLight>> = OnceLock::new();

/// Every ray traced, and who traced them: the GPU when it is on and can, else the CPU's threads (the same
/// bits either way: `horizon-gpu/tests/hip_light.rs`).
pub fn trace(volume: &Volume, rays: &[Ray]) -> (Lit, &'static str) {
    if crate::gpu_density::wanted()
        && let Some(gpu) = GPU.get_or_init(|| {
            horizon_gpu::hip::Hip::open()
                .and_then(horizon_gpu::light::HipLight::new)
                .map_err(|e| log::info!("Horizon: traces light on the CPU: {e}"))
                .ok()
        })
    {
        match gpu.trace(volume, rays) {
            Ok(lit) => return (lit, "gpu"),
            Err(e) => log::warn!("Horizon: traced light falls back to the CPU: {e}"),
        }
    }
    (trace_cpu(volume, rays), "cpu")
}

/// How many steps a ray of `blocks` reach takes.
pub fn steps(blocks: u32) -> u32 {
    blocks * (UNIT / STEP) as u32
}

/// The wire format and the client's store of received light live with the renderer, which reads them
/// while it meshes a section.
pub use horizon_client_render::traced_light::{
    CHANNEL, RECEIVED, Received, SECTION, clear, decode, encode, pack_section, receive,
    received_at, unpack_section,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_torch_glows_at_its_tip_and_glowstone_from_its_open_faces() {
        // A torch at (1, 1, 1); glowstone at (3, 1, 1) on stone, stone to its east.
        let cell = |p: [i32; 3]| match p {
            [1, 1, 1] => Cell {
                solid: false,
                color: [255, 200, 80],
                emission: 14,
                glow_at: Some(glow_point("minecraft:torch")),
            },
            [3, 1, 1] => Cell {
                solid: true,
                color: [250, 220, 120],
                emission: 15,
                glow_at: None,
            },
            [4, 1, 1] | [_, 0, _] => Cell {
                solid: true,
                color: [120; 3],
                emission: 0,
                glow_at: None,
            },
            _ => Cell::AIR,
        };
        let (volume, sources) = scene([0, 0, 0], [6, 4, 3], &cell);
        // The torch: one point, at its tip.
        assert_eq!(
            sources[0].at,
            [UNIT + UNIT / 2, UNIT + UNIT * 10 / 16, UNIT + UNIT / 2]
        );
        assert_eq!(sources[0].reach, 14);
        // Glowstone: its four open faces (west, up, north, south), not the stone's side or the floor's.
        assert_eq!(sources.len(), 1 + 4);
        assert!(sources[1..].iter().all(|s| s.energy == FULL_SOURCE));
        let west = sources[1..].iter().find(|s| s.at[0] < 3 * UNIT).unwrap();
        assert_eq!(west.at[1], UNIT + UNIT / 2);
        assert!(
            !sources[1..].iter().any(|s| s.at[0] > 4 * UNIT),
            "none toward the stone"
        );
        assert!(
            !sources[1..].iter().any(|s| s.at[1] < UNIT),
            "none into the floor"
        );
        assert_eq!(volume.solid[volume.index([3, 1, 1]).unwrap()], 1);
        assert_eq!(volume.solid[volume.index([1, 1, 1]).unwrap()], 0);
    }

    #[test]
    fn a_section_packs_to_about_four_kilobytes_and_back() {
        let levels: Vec<u8> = (0..SECTION).map(|i| (i % 16) as u8).collect();
        // Twenty tints: the four rarest go to the nearest of the sixteen kept.
        let tints: Vec<[u8; 3]> = (0..SECTION)
            .map(|i| {
                let k = (i % 20) as u8;
                if k < 16 {
                    [255, 255 - k * 8, 255 - k * 12]
                } else {
                    [255, 255 - (k - 16) * 8 - 2, 255 - (k - 16) * 12 - 1]
                }
            })
            .collect();
        let bytes = pack_section(&levels, &tints);
        assert_eq!(bytes.len(), SECTION / 2 + 1 + 16 * 3 + SECTION / 2);
        let (l, t) = unpack_section(&bytes).unwrap();
        assert_eq!(l, levels);
        for (a, b) in t.iter().zip(&tints) {
            assert!((0..3).all(|k| a[k].abs_diff(b[k]) <= 3), "{a:?} for {b:?}");
        }
        assert_eq!(unpack_section(&bytes[..100]), None);
    }

    #[test]
    fn a_section_goes_over_the_wire_and_is_kept() {
        let levels: Vec<u8> = (0..SECTION).map(|i| (i % 7) as u8).collect();
        let tints = vec![[255, 200, 150]; SECTION];
        let bytes = encode([3, -2, 7], Some(&pack_section(&levels, &tints)));
        assert_eq!(receive(&bytes), vec![[3, -2, 7]]);
        // x 3*16+1, y -2*16+0, z 7*16+0: cell 1 of the section.
        assert_eq!(received_at([49, -32, 112]), Some((1, [255, 200, 150])));
        assert_eq!(receive(&encode([3, -2, 7], None)), vec![[3, -2, 7]]);
        assert_eq!(received_at([49, -32, 112]), None);
        assert!(receive(&[2, 0]).is_empty());
    }

    #[test]
    fn a_light_gives_off_its_own_hue() {
        assert_eq!(glow_color([200, 100, 50]), [255, 127, 63]);
        assert_eq!(glow_color([0; 3]), [255; 3]);
    }
}
