//! The light kernel against the CPU reference (`horizon_gpu::light::trace_cpu`), bit for bit: random caves
//! of coloured blocks lit by random torches and a slanted sun, then a 64x64x64 volume for the time. Needs a
//! HIP device; skips (passes with a note) without one.
use horizon_gpu::hip::Hip;
use horizon_gpu::light::{HipLight, Sky, Source, UNIT, Volume, rays, trace_cpu};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo + 1) as u64) as i32
    }
}

fn random_scene(rng: &mut Rng, size: [i32; 3], sources: usize) -> (Volume, Vec<Source>, Sky) {
    let mut v = Volume::new(size);
    for i in 0..v.cells() {
        if rng.next() % 100 < 30 {
            v.solid[i] = 1;
            v.albedo[i] = [
                rng.range(0, 255) as u8,
                rng.range(0, 255) as u8,
                rng.range(0, 255) as u8,
            ];
        }
    }
    let sources = (0..sources)
        .map(|_| Source {
            at: [
                rng.range(0, size[0] * UNIT - 1),
                rng.range(0, size[1] * UNIT - 1),
                rng.range(0, size[2] * UNIT - 1),
            ],
            energy: rng.range(1 << 12, 1 << 20) as u32,
            reach: rng.range(4, 15) as u32,
            color: [
                rng.range(0, 255) as u8,
                rng.range(0, 255) as u8,
                rng.range(0, 255) as u8,
            ],
        })
        .collect();
    let sky = Sky {
        dir: [
            rng.range(-2000, 2000),
            -rng.range(2500, 4000),
            rng.range(-2000, 2000),
        ],
        energy: rng.range(1 << 10, 1 << 16) as u32,
        color: [255, 250, 235],
    };
    (v, sources, sky)
}

#[test]
fn the_gpu_lights_every_cell_as_the_cpu_does() {
    let Ok(hip) = Hip::open() else {
        eprintln!("no HIP device: skipped");
        return;
    };
    let light = match HipLight::new(hip) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("no light kernel ({e}): skipped");
            return;
        }
    };
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for n in 0..20 {
        let size = [rng.range(4, 24), rng.range(4, 24), rng.range(4, 24)];
        let (v, sources, sky) = random_scene(&mut rng, size, 6);
        let rays = rays(&v, &sources, 128, Some(sky), 2);
        let cpu = trace_cpu(&v, &rays);
        let gpu = light.trace(&v, &rays).expect("the GPU traces");
        if let Some(i) = (0..cpu.energy.len())
            .find(|&i| cpu.energy[i] != gpu.energy[i] || cpu.rgb[i] != gpu.rgb[i])
        {
            panic!(
                "scene {n}: cell {i}: the CPU has {} {:?}, the GPU {} {:?}",
                cpu.energy[i], cpu.rgb[i], gpu.energy[i], gpu.rgb[i]
            );
        }
    }
    // The time of a big one: a 64-block cube, 200 torches, the sun at two rays a block.
    let (v, sources, sky) = random_scene(&mut rng, [64, 64, 64], 200);
    let rays = rays(&v, &sources, 256, Some(sky), 2);
    let t = std::time::Instant::now();
    let cpu = trace_cpu(&v, &rays);
    let cpu_time = t.elapsed();
    let t = std::time::Instant::now();
    let gpu = light.trace(&v, &rays).expect("the GPU traces");
    let gpu_time = t.elapsed();
    assert_eq!(cpu, gpu);
    eprintln!(
        "{} rays over 64^3: CPU {cpu_time:?}, GPU {gpu_time:?}",
        rays.len()
    );
}
