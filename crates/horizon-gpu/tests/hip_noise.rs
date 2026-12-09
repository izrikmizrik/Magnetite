//! Stage 5a: one noise function on 1M points, GPU bits equal to the CPU's.
//!
//! Skips (passes with a note) on a machine without a usable HIP device, so CI
//! and players without an AMD card are not affected.
use horizon_core::{
    noise::{NoiseStack, NormalNoise},
    random::XoroshiroRandom,
};
use horizon_gpu::{
    hip::Hip,
    noise::{HipNoise, PerlinStack, get3_cpu},
};
use std::time::Instant;

fn hip_or_skip() -> Option<HipNoise> {
    let hip = match Hip::open() {
        Ok(hip) => hip,
        Err(error) => {
            eprintln!("skipped: no HIP device ({error})");
            return None;
        }
    };
    match HipNoise::new(hip) {
        Ok(noise) => Some(noise),
        Err(error) => {
            eprintln!("skipped: HIP noise unavailable ({error})");
            None
        }
    }
}

/// A vanilla-shaped normal noise: overworld `continentalness`'s octaves.
fn stack(seed: i64) -> NoiseStack {
    let noise =
        NormalNoise::create_parity(-9, &[1.0, 1.0, 2.0, 2.0, 2.0, 1.0, 1.0, 1.0, 1.0]).unwrap();
    noise.create(&mut XoroshiroRandom::new(seed)).unwrap()
}

/// SplitMix64, for points that do not depend on any library.
struct Points(u64);
impl Points {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, span: f64) -> f64 {
        (self.unit() * 2.0 - 1.0) * span
    }
}

/// 1M points: the world's usual range at block and quart scale, the far
/// border, both sides of `wrap`'s 2^24 bound, and extreme or odd values.
fn points(count: usize) -> Vec<[f64; 3]> {
    let mut random = Points(0x5eed);
    let mut out = Vec::with_capacity(count);
    let edge = 16_777_216.0_f64;
    let specials = [
        0.0,
        -0.0,
        0.5,
        -0.5,
        edge,
        -edge,
        f64::from_bits(edge.to_bits() - 1),
        -f64::from_bits(edge.to_bits() - 1),
        33_554_432.0,
        -33_554_432.0,
        30_000_000.0,
        -30_000_000.0,
        2_147_483_648.0,
        -2_147_483_649.0,
        1e300,
        -1e300,
        f64::MIN_POSITIVE,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    for i in 0..count {
        let point = match i % 8 {
            // Block coordinates scaled the way the density functions scale them.
            0..=3 => [
                random.range(30_000_000.0) * 0.25,
                random.range(400.0),
                random.range(30_000_000.0) * 0.25,
            ],
            4 | 5 => [
                random.range(5000.0),
                random.range(320.0),
                random.range(5000.0),
            ],
            6 => [
                random.range(1.0e9),
                random.range(1.0e9),
                random.range(1.0e9),
            ],
            _ => {
                let pick = |r: &mut Points| specials[(r.next() % specials.len() as u64) as usize];
                [pick(&mut random), random.range(100.0), pick(&mut random)]
            }
        };
        out.push(point);
    }
    out
}

#[test]
fn hip_perlin_stack_matches_cpu_bits() {
    let Some(gpu) = hip_or_skip() else {
        return;
    };
    let points = points(1 << 20);
    for seed in [0_i64, 12345, -7_045_216_784_112_301_451] {
        let stack = stack(seed);
        let flat = PerlinStack::from_stack(&stack).expect("normal noise is all Perlin layers");
        let device_stack = gpu.upload(&flat).unwrap();

        let started = Instant::now();
        let cpu = get3_cpu(&stack, &points);
        let cpu_time = started.elapsed();
        // The first launch pays for loading; time the second.
        gpu.get3(&device_stack, &points[..1024]).unwrap();
        let started = Instant::now();
        let gpu_values = gpu.get3(&device_stack, &points).unwrap();
        let gpu_time = started.elapsed();

        let mismatches: Vec<usize> = (0..points.len())
            // A NaN (from an infinite or NaN coordinate, never a world's) may
            // carry another payload or sign on another chip; any NaN matches.
            .filter(|&i| {
                cpu[i].to_bits() != gpu_values[i].to_bits()
                    && !(cpu[i].is_nan() && gpu_values[i].is_nan())
            })
            .collect();
        eprintln!(
            "{} seed {seed}: {} layers, {} points, CPU {:.1} ms (1 thread), GPU {:.1} ms with copies, {} mismatches",
            gpu.hip().name(),
            flat.layer_count(),
            points.len(),
            cpu_time.as_secs_f64() * 1e3,
            gpu_time.as_secs_f64() * 1e3,
            mismatches.len()
        );
        if let Some(&i) = mismatches.first() {
            panic!(
                "seed {seed}: point {:?} CPU {} ({:#x}) GPU {} ({:#x})",
                points[i],
                cpu[i],
                cpu[i].to_bits(),
                gpu_values[i],
                gpu_values[i].to_bits()
            );
        }
    }
}
