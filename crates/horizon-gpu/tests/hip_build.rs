//! The build kernel against the CPU reference (`horizon_gpu::build::plan_cpu`), bit for bit: random plans of
//! every op (boxes of every mode, cylinders, spheres and domes, cones, filled columns over a random ground,
//! hollow or not, overlapping), then a 2-million-block plan for the time. Needs a HIP device; skips (passes
//! with a note) without one.
use horizon_gpu::build::{BoxMode, HipBuild, Op, Plan, plan_cpu};
use horizon_gpu::hip::Hip;

/// A small deterministic generator: the test repeats.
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
    fn real(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() % 1_000_000) as f64 / 1_000_000.0 * (hi - lo)
    }
}

fn random_plan(rng: &mut Rng) -> Plan {
    let (width, depth) = (rng.range(4, 40), rng.range(4, 40));
    let mut goals = Vec::new();
    let mut grounds = Vec::new();
    for _ in 0..width * depth {
        grounds.push(if rng.range(0, 20) == 0 {
            i32::MIN
        } else {
            rng.range(50, 80)
        });
        goals.push(rng.range(55, 75));
    }
    let mut ops = Vec::new();
    for _ in 0..rng.range(1, 8) {
        let palette = rng.range(1, 9) as u16;
        let c = [rng.range(-10, 40), rng.range(50, 90), rng.range(-10, 40)];
        let hollow = rng.range(0, 1) == 1;
        ops.push(match rng.range(0, 4) {
            0 => {
                let hi = [
                    c[0] + rng.range(0, 20),
                    c[1] + rng.range(0, 20),
                    c[2] + rng.range(0, 20),
                ];
                let modes = [
                    BoxMode::Solid,
                    BoxMode::Hollow,
                    BoxMode::Walls,
                    BoxMode::Outline,
                    BoxMode::Floor,
                ];
                Op::Box {
                    lo: c,
                    hi,
                    mode: modes[rng.range(0, 4) as usize],
                    palette,
                }
            }
            1 => {
                let radius = rng.real(0.0, 12.0);
                Op::Cylinder {
                    center: c,
                    height: rng.range(1, 20),
                    r_ceil: radius.ceil() as i32,
                    outer: (radius + 0.35) * (radius + 0.35),
                    inner: (radius - 0.65).max(0.0).powi(2),
                    hollow,
                    palette,
                }
            }
            2 => {
                let radius = rng.real(0.0, 12.0);
                let r_ceil = radius.ceil() as i32;
                Op::Sphere {
                    center: c,
                    y_start: if rng.range(0, 1) == 1 { 0 } else { -r_ceil },
                    r_ceil,
                    outer: (radius + 0.35).powi(2),
                    inner: (radius - 0.85).max(0.0).powi(2),
                    hollow,
                    palette,
                }
            }
            3 => Op::Cone {
                center: c,
                height: rng.range(1, 20),
                radius: rng.real(0.0, 12.0),
                hollow,
                palette,
            },
            _ => Op::Columns {
                x0: 0,
                z0: 0,
                width,
                depth,
                offset: 0,
                palette,
                dirt: 10,
                air: 11,
            },
        });
    }
    Plan {
        ops,
        goals,
        grounds,
        origin: [-25, 40, -25],
        size: [80, 70, 80],
    }
}

#[test]
fn the_gpu_plans_every_block_as_the_cpu_does() {
    let Ok(hip) = Hip::open() else {
        eprintln!("no HIP device: skipped");
        return;
    };
    let build = match HipBuild::new(hip) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("no build kernel ({e}): skipped");
            return;
        }
    };
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for n in 0..60 {
        let plan = random_plan(&mut rng);
        let cpu = plan_cpu(&plan);
        let gpu = build.plan(&plan).expect("the GPU plans");
        if let Some(i) = (0..cpu.len()).find(|&i| cpu[i] != gpu[i]) {
            panic!(
                "plan {n}: at {:?} the CPU has {}, the GPU {}\n{plan:?}",
                plan.position(i),
                cpu[i],
                gpu[i]
            );
        }
    }
    // A 2-million-block plan: a 200x50x200 box under a sphere and a cone.
    let big = Plan {
        ops: vec![
            Op::Box {
                lo: [0, 0, 0],
                hi: [199, 49, 199],
                mode: BoxMode::Solid,
                palette: 1,
            },
            Op::Sphere {
                center: [100, 25, 100],
                y_start: -40,
                r_ceil: 40,
                outer: 40.35f64.powi(2),
                inner: 0.0,
                hollow: false,
                palette: 2,
            },
            Op::Cone {
                center: [50, 0, 50],
                height: 50,
                radius: 30.0,
                hollow: true,
                palette: 3,
            },
        ],
        goals: vec![],
        grounds: vec![],
        origin: [0, 0, 0],
        size: [200, 50, 200],
    };
    let t = std::time::Instant::now();
    let cpu = plan_cpu(&big);
    let cpu_time = t.elapsed();
    let t = std::time::Instant::now();
    let gpu = build.plan(&big).expect("the GPU plans");
    let gpu_time = t.elapsed();
    assert_eq!(cpu, gpu, "2 million blocks");
    eprintln!("2 000 000 blocks: CPU threads {cpu_time:?}, GPU {gpu_time:?} (with the copies)");
}
