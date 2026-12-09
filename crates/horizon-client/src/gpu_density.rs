//! Terrain density on the GPU ahead of the chunk workers (stage 7 of the CPU/GPU plan,
//! `docs/design/server-content-delivery.md` §8.3): a thread of its own computes the
//! `final_density` of chunks asked for ahead (`/pregen`'s next rows), a batch at a time, and
//! the generator's noise fill takes them ([`PrecomputedDensity`]) instead of sampling the
//! density itself. The values are the CPU's bit for bit (`horizon-gpu/tests/hip_fill.rs`), so a
//! world generates the same chunks with it on or off.
//!
//! Off by default: `HORIZON_GPU=1` turns it on. Without a HIP device, a kernel built for its
//! architecture, or a density graph the compiler takes, it logs why and everything stays on
//! the CPU. The program is uploaded once, when the level opens, and stays until it closes.
use horizon_core::{noise::DensityVolume, position::ChunkPos};
use horizon_gpu::{
    density::{DensityProgram, DeviceProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::generator::{OverworldGenerator, PrecomputedDensity};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// Chunks a batch samples at most: the transfer back is ~0.07 ms a chunk whatever the size, the
/// launches cost less per chunk the more there are.
const BATCH: usize = 256;
/// Chunks computed or queued at most: an overworld chunk's density is 384 KB.
const AHEAD: usize = 1024;

/// Whether `HORIZON_GPU` asks for the GPU.
pub fn wanted() -> bool {
    std::env::var("HORIZON_GPU").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

#[derive(Default)]
struct State {
    queue: VecDeque<ChunkPos>,
    ready: HashMap<ChunkPos, Vec<f32>>,
    /// Every chunk queued and not yet dropped behind the work: asked once.
    asked: HashSet<ChunkPos>,
    closed: bool,
}

/// The densities computed ahead, and the thread computing them.
pub struct GpuDensity {
    state: Mutex<State>,
    wake: Condvar,
    min_y: i32,
    height: usize,
    taken: AtomicU64,
    missed: AtomicU64,
}

impl GpuDensity {
    /// The GPU's densities for `generator`'s chunks, installed into it, if the GPU can take its
    /// density graph; None (with the reason logged) when it can't.
    pub fn start(generator: &OverworldGenerator) -> Option<Arc<Self>> {
        let fail = |why: String| -> Option<Arc<Self>> {
            log::info!("Horizon: terrain density stays on the CPU: {why}");
            None
        };
        let program = match DensityProgram::compile(&generator.final_density()) {
            Ok(program) => program,
            Err(why) => return fail(why.to_string()),
        };
        let gpu = match Hip::open().and_then(HipDensity::new) {
            Ok(gpu) => gpu,
            Err(why) => return fail(why.to_string()),
        };
        let device = match gpu.upload(&program) {
            Ok(device) => device,
            Err(why) => return fail(why.to_string()),
        };
        let (min_y, height) = generator.noise_range();
        let this = Arc::new(Self {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            min_y,
            height: height as usize,
            taken: AtomicU64::new(0),
            missed: AtomicU64::new(0),
        });
        let worker = Arc::downgrade(&this);
        let spawned = std::thread::Builder::new()
            .name("gpu-density".into())
            .spawn(move || run(&worker, &gpu, &device));
        if let Err(why) = spawned {
            return fail(why.to_string());
        }
        generator.set_precomputed_density(this.clone());
        log::info!(
            "Horizon: terrain density on the GPU ({} instructions, batches of {BATCH})",
            program.instruction_count()
        );
        Some(this)
    }

    /// Queue `chunks` (in the order they will be generated) that aren't asked for yet, while
    /// fewer than [`AHEAD`] wait; `behind` forgets the chunks north of it, done with.
    pub fn ask(&self, chunks: impl IntoIterator<Item = ChunkPos>, behind: Option<i32>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(z) = behind {
            state.asked.retain(|c| c.z >= z);
            state.ready.retain(|c, _| c.z >= z);
        }
        let mut added = false;
        for chunk in chunks {
            if state.queue.len() + state.ready.len() >= AHEAD {
                break;
            }
            if state.asked.insert(chunk) {
                state.queue.push_back(chunk);
                added = true;
            }
        }
        drop(state);
        if added {
            self.wake.notify_one();
        }
    }

    /// Chunks filled from the GPU's densities, and chunks of a plain volume that found none.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.taken.load(Ordering::Relaxed),
            self.missed.load(Ordering::Relaxed),
        )
    }
}

impl Drop for GpuDensity {
    fn drop(&mut self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.wake.notify_all();
    }
}

impl PrecomputedDensity for GpuDensity {
    fn take(&self, chunk: ChunkPos, volume: DensityVolume) -> Option<Vec<f32>> {
        if volume.minimum()[1] != self.min_y || volume.sizes()[1] != self.height {
            return None;
        }
        let found = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ready
            .remove(&chunk);
        let counter = if found.is_some() {
            &self.taken
        } else {
            &self.missed
        };
        counter.fetch_add(1, Ordering::Relaxed);
        found
    }
}

/// The thread: a batch from the queue's front at a time, until the level closes. A failed
/// batch stops it: the chunks it held are generated on the CPU.
fn run(this: &std::sync::Weak<GpuDensity>, gpu: &HipDensity, device: &DeviceProgram) {
    loop {
        // The thread holds the densities only while it works on them: an idle wait lets go,
        // so the level closing drops them, and the program on the device with them.
        let Some(owner) = this.upgrade() else { return };
        let batch: Vec<ChunkPos> = {
            let mut state = owner.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return;
            }
            if state.queue.is_empty() {
                let (state, _) = owner
                    .wake
                    .wait_timeout(state, std::time::Duration::from_millis(500))
                    .unwrap_or_else(|e| e.into_inner());
                drop(state);
                drop(owner);
                continue;
            }
            let n = state.queue.len().min(BATCH);
            state.queue.drain(..n).collect()
        };
        let origins: Vec<[i32; 3]> = batch
            .iter()
            .map(|c| [c.x.wrapping_shl(4), owner.min_y, c.z.wrapping_shl(4)])
            .collect();
        let values = match gpu.sample_volumes(device, &origins, [16, owner.height, 16]) {
            Ok(values) => values,
            Err(why) => {
                log::warn!("Horizon: terrain density on the GPU stopped: {why}");
                return;
            }
        };
        let per_chunk = 16 * owner.height * 16;
        let mut state = owner.state.lock().unwrap_or_else(|e| e.into_inner());
        for (chunk, density) in batch.into_iter().zip(values.chunks_exact(per_chunk)) {
            // A chunk dropped behind the work while its batch ran isn't wanted any more.
            if state.asked.contains(&chunk) {
                state.ready.insert(chunk, density.to_vec());
            }
        }
    }
}
