//! Terrain density on the GPU ahead of the chunk workers (stage 7 of the CPU/GPU plan,
//! `docs/design/server-content-delivery.md` §8.3): a thread of its own computes the
//! `final_density` of chunks asked for ahead (`/pregen`'s next rows), a batch at a time, and
//! the generator's noise fill takes them ([`PrecomputedDensity`]) instead of sampling the
//! density itself. The values are the CPU's bit for bit (`horizon-gpu/tests/hip_fill.rs`), so a
//! world generates the same chunks with it on or off.
//!
//! With the density the GPU computes the noise aquifer's answer for every block too
//! (`horizon-gpu/tests/hip_aquifer.rs`), when the world's aquifer is one it repeats.
//!
//! Off by default: `HORIZON_GPU=1` turns it on. Without a HIP device, a kernel built for its
//! architecture, or a density graph the compiler takes, it logs why and everything stays on
//! the CPU. The program is uploaded once, when the level opens, and stays until it closes.
use crate::gpu_prefetch::{Predictor, Sighting};
use horizon_core::{noise::DensityVolume, position::ChunkPos};
use horizon_gpu::{
    aquifer::{AquiferParams, AquiferPrograms, DeviceAquifer, HipAquifer},
    density::{DensityProgram, DeviceProgram, HipDensity},
    hip::Hip,
};
use horizon_world::worldgen::{
    aquifer::AquiferSurfaces,
    generator::{OverworldGenerator, PrecomputedDensity},
    terrain::density_signs,
};

/// A batch's values: the density alone, or the aquifer's answers.
enum Sampled {
    Density(Vec<f32>),
    Answers(Vec<u8>),
}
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
/// Chunks computed or queued at most: an overworld chunk's density is 384 KB, its aquifer
/// answers as much again.
pub const AHEAD: usize = 1024;

/// Whether `HORIZON_GPU` asks for the GPU.
pub fn wanted() -> bool {
    std::env::var("HORIZON_GPU").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// A chunk's density, or its aquifer answers (which carry the density's sign) when the GPU
/// computed those instead.
enum Ready {
    Density(Vec<f32>),
    Answers(Vec<u8>),
}

#[derive(Default)]
struct State {
    queue: VecDeque<ChunkPos>,
    ready: HashMap<ChunkPos, Ready>,
    /// The first row the last `ask` asked for (a measurement: where the misses lie).
    asked_from: Option<i32>,
    /// Misses never asked for, by their row less `asked_from`.
    unasked_rows: std::collections::BTreeMap<i32, u64>,
    /// Every chunk queued and not yet dropped behind the work: asked once.
    asked: HashSet<ChunkPos>,
    /// The players' latest positions (seconds since `GpuDensity::epoch`), for the thread to
    /// predict from; a newer snapshot replaces one not taken yet.
    sightings: Option<(f64, Vec<Sighting>)>,
    /// When the last snapshot came.
    observed: f64,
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
    /// Batches run, and the time spent running them (nanoseconds).
    batches: AtomicU64,
    batch_nanos: AtomicU64,
    /// Misses never asked for, and asked for but not computed yet; computed chunks the
    /// generation passed without taking.
    unasked: AtomicU64,
    unused: AtomicU64,
    epoch: std::time::Instant,
    /// The bytes of one chunk's answers, and how many bytes they may take in RAM all told
    /// (queued ones counted as if computed); `u64::MAX` until the thread has read the machine.
    chunk_bytes: u64,
    budget: AtomicU64,
}

/// How much RAM the answers computed ahead may take: `HORIZON_GPU_RAM_MB` (`server.toml`'s
/// `[gpu] ram_mb`) when set above 0, else 5 % of the memory the process may use (the container's
/// limit where there is one, else the machine's), between 128 MB and 2 GB.
fn ram_budget() -> (u64, &'static str) {
    const MB: u64 = 1 << 20;
    if let Some(mb) = std::env::var("HORIZON_GPU_RAM_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&mb| mb > 0)
    {
        return (mb * MB, "set");
    }
    let limit = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok());
    match limit.into_iter().chain(horizon_system::ram_bytes()).min() {
        Some(bytes) => ((bytes / 20).clamp(128 * MB, 2048 * MB), "auto"),
        None => (512 * MB, "auto, memory unknown"),
    }
}

impl GpuDensity {
    /// Where the players are now: the GPU's thread predicts where they go and computes the
    /// chunks they'd reach. Only stores them; the tick never waits for the GPU.
    pub fn observe(&self, players: Vec<Sighting>) {
        let now = self.epoch.elapsed().as_secs_f64();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A tick's worth apart at most: a client's frames come faster than the ticks.
        if now - state.observed < 0.05 {
            return;
        }
        state.observed = now;
        state.sightings = Some((now, players));
        drop(state);
        self.wake.notify_one();
    }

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
        let aquifer = match aquifer(generator, &gpu) {
            Ok(aquifer) => Some(aquifer),
            Err(why) => {
                log::info!("Horizon: the aquifer stays on the CPU: {why}");
                None
            }
        };
        // The levels' sampler and cache, not the generator, which holds this.
        let aquifer = aquifer.zip(generator.aquifer_surfaces());
        let with_aquifer = aquifer.is_some();
        let (min_y, height) = generator.noise_range();
        let this = Arc::new(Self {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            min_y,
            height: height as usize,
            taken: AtomicU64::new(0),
            missed: AtomicU64::new(0),
            batches: AtomicU64::new(0),
            batch_nanos: AtomicU64::new(0),
            unasked: AtomicU64::new(0),
            unused: AtomicU64::new(0),
            epoch: std::time::Instant::now(),
            chunk_bytes: (16 * height as u64 * 16) * if with_aquifer { 1 } else { 4 },
            budget: AtomicU64::new(u64::MAX),
        });
        let worker = Arc::downgrade(&this);
        let spawned = std::thread::Builder::new()
            .name("gpu-density".into())
            .spawn(move || {
                // Off the caller's thread: reading the machine's memory can take a moment.
                let (budget, how) = ram_budget();
                if let Some(owner) = worker.upgrade() {
                    owner.budget.store(budget, Ordering::Relaxed);
                }
                log::info!(
                    "Horizon: the GPU's terrain may hold {} MB of answers in RAM ({how})",
                    budget >> 20
                );
                run(&worker, &gpu, &device, aquifer.as_ref())
            });
        if let Err(why) = spawned {
            return fail(why.to_string());
        }
        generator.set_precomputed_density(this.clone());
        log::info!(
            "Horizon: terrain density{} on the GPU ({} instructions, batches of {BATCH})",
            if with_aquifer { " and the aquifer" } else { "" },
            program.instruction_count()
        );
        Some(this)
    }

    /// Queue `chunks` (in the order they will be generated) that aren't asked for yet, while
    /// fewer than [`AHEAD`] wait; forgets the chunks `passed` says the generation is done with.
    pub fn ask(
        &self,
        chunks: impl IntoIterator<Item = ChunkPos>,
        passed: impl Fn(ChunkPos) -> bool,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.asked.retain(|c| !passed(*c));
        let before = state.ready.len();
        state.ready.retain(|c, _| !passed(*c));
        self.unused
            .fetch_add((before - state.ready.len()) as u64, Ordering::Relaxed);
        let mut added = false;
        let mut first = true;
        for chunk in chunks {
            if first {
                state.asked_from = Some(chunk.z);
                first = false;
            }
            // The queue alone: computed chunks are taken or passed, and counting them
            // would leave the far end of the chunks asked for unasked.
            let held = (state.queue.len() + state.ready.len()) as u64 * self.chunk_bytes;
            if state.queue.len() >= AHEAD || held >= self.budget.load(Ordering::Relaxed) {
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

    /// Logs how much the GPU's terrain was used so far.
    pub fn report(&self, misses: bool) {
        if misses {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.unasked_rows.is_empty() {
                log::info!(
                    "Horizon: the GPU's misses never asked for, by row from the first asked: {:?};                      {} queued, {} ready",
                    state.unasked_rows,
                    state.queue.len(),
                    state.ready.len()
                );
            }
        }
        let (taken, missed) = self.counts();
        let batches = self.batches.load(Ordering::Relaxed);
        let (queued, ready, asked) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.queue.len(), state.ready.len(), state.asked.len())
        };
        log::info!(
            "Horizon: the GPU's terrain now: {queued} queued, {ready} computed and waiting ({} MB), {asked} asked for",
            ready * 16 * self.height * 16 / (1 << 20)
        );
        if batches > 0 {
            log::info!(
                "Horizon: the GPU's terrain: {taken} chunks taken, {missed} generated without ({} never asked for), {} computed and not taken, {batches} batches, {:.1} ms each",
                self.unasked.load(Ordering::Relaxed),
                self.unused.load(Ordering::Relaxed),
                self.batch_nanos.load(Ordering::Relaxed) as f64 / batches as f64 / 1e6
            );
        }
    }

    /// What the panel's Load page and `GET /api/v1/status` show: the counts of [`Self::report`] as JSON.
    pub fn snapshot(&self) -> serde_json::Value {
        let (taken, missed) = self.counts();
        let batches = self.batches.load(Ordering::Relaxed);
        let (queued, ready) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.queue.len() as u64, state.ready.len() as u64)
        };
        let budget = self.budget.load(Ordering::Relaxed);
        serde_json::json!({
            "backend": "hip",
            "taken": taken,
            "generated_without": missed,
            "queued": queued,
            "ready": ready,
            "ready_mb": ready * self.chunk_bytes / (1 << 20),
            "budget_mb": if budget == u64::MAX { 0 } else { budget / (1 << 20) },
            "lead_seconds": crate::gpu_prefetch::lead_seconds(),
            "batches": batches,
            "batch_ms": if batches == 0 { 0.0 } else { self.batch_nanos.load(Ordering::Relaxed) as f64 / batches as f64 / 1e6 },
        })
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
        self.report(false);
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.wake.notify_all();
    }
}

impl PrecomputedDensity for GpuDensity {
    fn take(&self, chunk: ChunkPos, volume: DensityVolume) -> Option<Vec<f32>> {
        self.take_terrain(chunk, volume).map(|(density, _)| density)
    }
    fn take_terrain(
        &self,
        chunk: ChunkPos,
        volume: DensityVolume,
    ) -> Option<(Vec<f32>, Option<Vec<u8>>)> {
        if volume.minimum()[1] != self.min_y || volume.sizes()[1] != self.height {
            return None;
        }
        let found = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let found = state.ready.remove(&chunk);
            if found.is_none() {
                if state.asked.remove(&chunk) {
                    // Generated without: the GPU needn't compute it any more.
                    state.queue.retain(|c| *c != chunk);
                } else {
                    self.unasked.fetch_add(1, Ordering::Relaxed);
                    if let Some(from) = state.asked_from {
                        *state.unasked_rows.entry(chunk.z - from).or_default() += 1;
                    }
                }
            }
            found
        };
        let counter = if found.is_some() {
            &self.taken
        } else {
            &self.missed
        };
        counter.fetch_add(1, Ordering::Relaxed);
        found.map(|ready| match ready {
            Ready::Density(density) => (density, None),
            Ready::Answers(answers) => (density_signs(&answers), Some(answers)),
        })
    }
}

/// The aquifer's kernels and noises on the GPU, if it can repeat `generator`'s aquifer.
fn aquifer(
    generator: &OverworldGenerator,
    gpu: &HipDensity,
) -> Result<(HipAquifer, DeviceAquifer), String> {
    let samplers = generator
        .aquifer_samplers()
        .ok_or("the world has no noise aquifer")?;
    let p = generator
        .aquifer_gpu_params()
        .ok_or("its random source isn't Xoroshiro")?;
    let programs = AquiferPrograms::compile(&samplers).map_err(|e| e.to_string())?;
    let kernels = HipAquifer::new(gpu).map_err(|e| e.to_string())?;
    let params = AquiferParams {
        random: p.random,
        sea_level: p.sea_level,
        default_fluid: p.default_fluid.0,
        lava: p.lava.0,
        air: p.air.0,
        disabled: p.disabled,
        classes: p.classes,
    };
    let device = kernels
        .upload(gpu, &programs, params)
        .map_err(|e| e.to_string())?;
    Ok((kernels, device))
}

/// The thread: a batch from the queue's front at a time, until the level closes. A failed
/// batch stops it: the chunks it held are generated on the CPU.
fn run(
    this: &std::sync::Weak<GpuDensity>,
    gpu: &HipDensity,
    device: &DeviceProgram,
    aquifer: Option<&((HipAquifer, DeviceAquifer), AquiferSurfaces)>,
) {
    let mut predictor = Predictor::with_lead(crate::gpu_prefetch::lead_seconds());
    let mut reported = std::time::Instant::now();
    loop {
        // The thread holds the densities only while it works on them: an idle wait lets go,
        // so the level closing drops them, and the program on the device with them.
        let Some(owner) = this.upgrade() else { return };
        let sightings = owner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sightings
            .take();
        if let Some((now, players)) = sightings {
            let chunks = predictor.predict(now, &players);
            owner.ask(chunks, |c| predictor.passed(c));
            // In play, nothing ends the way `/pregen` does: say how it goes now and then.
            if reported.elapsed() >= std::time::Duration::from_secs(30) {
                reported = std::time::Instant::now();
                owner.report(false);
            }
        }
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
        let started = std::time::Instant::now();
        let sampled = match aquifer {
            Some(((kernels, aquifer), surfaces)) => kernels
                .sample(
                    gpu,
                    device,
                    aquifer,
                    &origins,
                    owner.height,
                    false,
                    |columns| surfaces.levels(columns),
                )
                .map(|batch| Sampled::Answers(batch.answers)),
            None => gpu
                .sample_volumes(device, &origins, [16, owner.height, 16])
                .map(Sampled::Density),
        };
        let sampled = match sampled {
            Ok(sampled) => sampled,
            Err(why) => {
                log::warn!("Horizon: terrain density on the GPU stopped: {why}");
                return;
            }
        };
        owner.batches.fetch_add(1, Ordering::Relaxed);
        owner
            .batch_nanos
            .fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        let per_chunk = 16 * owner.height * 16;
        let mut state = owner.state.lock().unwrap_or_else(|e| e.into_inner());
        for (i, chunk) in batch.into_iter().enumerate() {
            // A chunk dropped behind the work while its batch ran isn't wanted any more.
            if state.asked.contains(&chunk) {
                let part = i * per_chunk..(i + 1) * per_chunk;
                let ready = match &sampled {
                    Sampled::Density(density) => Ready::Density(density[part].to_vec()),
                    Sampled::Answers(answers) => Ready::Answers(answers[part].to_vec()),
                };
                state.ready.insert(chunk, ready);
            }
        }
    }
}
