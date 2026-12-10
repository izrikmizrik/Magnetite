//! `build JSON` and `build-undo [STEPS]` on the control endpoint: the game MCP's builder
//! (`horizon_client::builder`, the same JSON as `horizon-ctl build`) for a dedicated server, so an agent
//! builds through `POST /api/v1/world/build` or the server's MCP without a player in the world. It is the
//! game's own build (`runtime/builder_control.rs`) run in the overworld as an operator: roads and
//! terraforming read the ground, stairs and doors turn with a rotated build, and the blocks a build replaced
//! go on an undo stack (30 builds) until the server stops. Survival's item checks don't apply: the console
//! builds.
//!
//! A build never stops the server for long, however big: the work that needs no world (the size of its
//! area, its plan) runs on a thread of its own, and what reads or changes the world (the ground's height,
//! the blocks) is done a slice at a time, [`BUDGET`] a tick at most. A server nobody plays on keeps no chunk
//! loaded, so a build first forces the chunks of its area that aren't (as `/forceload add` does), waits for
//! them (a minute at most) and lets them go once it is done; chunks someone else forced stay forced. Builds
//! and undos run one after another, in the order they came; each answers when it is done.

use super::{Game, ServerState};
use crate::game::builder_control::{ServerApply, grid_region_apply, plan_server_build};
use horizon_client::builder::grid::GridPlan;
use horizon_client::builder::{self, BuildRequest};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// The most chunks one build may span.
const MAX_CHUNKS: i64 = 32 * 32;
/// The most blocks one build may change.
pub(super) const MAX_BLOCKS: usize = 1 << 22;
/// A region of a big build, each way in chunks: what is forced, planned and placed at once.
const REGION_CHUNKS: i32 = 16;
/// The game thread's time for builds in one tick: a tick has 50 ms.
const BUDGET: Duration = Duration::from_millis(5);

type Area = ((i32, i32), (i32, i32));

/// What a job does.
enum Kind {
    Build(Box<BuildRequest>),
    Undo(usize),
}

/// Where a job is.
enum Phase {
    /// The size of a build's area, on its thread.
    Sizing(Receiver<Result<(Area, bool, bool), String>>),
    /// The area is known; its chunks are forced and come.
    Waiting {
        until: Instant,
    },
    /// A road's or terraforming's ground, read column by column: the chunks left, the heights read.
    Ground(Vec<(i32, i32)>, HashMap<(i32, i32), i32>),
    /// The plan, on its thread.
    Planning(Receiver<Result<ServerApply, String>>),
    Applying(ServerApply),
    /// A big build's grid and its regions, on its thread.
    RegionPlanning(Receiver<Result<Arc<RegionPlan>, String>>),
    /// A big build region by region: only the region's chunks forced, its blocks placed, then the next.
    Region {
        plan: Arc<RegionPlan>,
        index: usize,
        stage: RegionStage,
        total: ServerApply,
    },
}

/// A big build's grid plan, worked out once, and its cells by region.
struct RegionPlan {
    request: BuildRequest,
    grid: GridPlan,
    cells: Vec<u16>,
    /// Each region's chunks and the grid cells in it with a block.
    regions: Vec<(Area, Vec<u32>)>,
    by: &'static str,
    ms: f64,
}

/// Where a region is.
enum RegionStage {
    Waiting(Instant),
    Planning(Receiver<Result<ServerApply, String>>),
    Applying(ServerApply),
}

struct Job {
    kind: Kind,
    reply: Sender<String>,
    phase: Phase,
    area: Option<Area>,
    ground: bool,
    /// Block by block with every update (`"updates": true`), or whole sections at once (the default).
    updates: bool,
    /// The chunks this job forced, to let go of after.
    forced: Vec<(i32, i32)>,
    started: Instant,
    /// The game thread's longest slice for this job, and the ticks it took.
    longest: Duration,
    /// The phase the longest slice began in.
    slowest: &'static str,
    ticks: u32,
}

impl Phase {
    fn name(&self) -> &'static str {
        match self {
            Phase::Sizing(_) => "sizing",
            Phase::Waiting { .. } => "waiting",
            Phase::Ground(..) => "ground",
            Phase::Planning(_) => "planning",
            Phase::Applying(_) => "applying",
            Phase::RegionPlanning(_) => "planning regions",
            Phase::Region { .. } => "region",
        }
    }
}

thread_local! {
    static JOBS: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
}

/// Whether a request's ops follow the ground: a road or terraforming, at any depth.
fn follows_ground(request: &Value) -> bool {
    match request {
        Value::Object(m) => {
            matches!(
                m.get("op").and_then(Value::as_str),
                Some("road" | "terraform")
            ) || m.values().any(follows_ground)
        }
        Value::Array(a) => a.iter().any(follows_ground),
        _ => false,
    }
}

/// The chunks a request touches, `(x0, z0)..=(x1, z1)`: its shapes on a made-up ground, since only their
/// height follows the real one. The ground is a checkerboard, so flattening and smoothing change every
/// column of their area, as they would on real, uneven ground.
pub(super) fn chunk_area(request: &BuildRequest) -> Result<((i32, i32), (i32, i32)), String> {
    sized_area(request).map(|(a, _)| a)
}

/// A request's chunks, and whether it goes region by region: a request the grid plans (boxes, shapes, on
/// no ground) is sized from its grid's frame and has no limit; any other from its blocks, within
/// [`MAX_CHUNKS`].
fn sized_area(request: &BuildRequest) -> Result<(Area, bool), String> {
    let flat = |_: i32, _: i32| None;
    if let Some(grid) = horizon_client::builder::grid::grid_plan(request, &flat)
        && grid.plan.grounds.is_empty()
    {
        let (lo, hi) = grid.world_bounds(request)?;
        return Ok((((lo[0] >> 4, lo[2] >> 4), (hi[0] >> 4, hi[2] >> 4)), true));
    }
    blocks_area(request).map(|a| (a, false))
}

fn blocks_area(request: &BuildRequest) -> Result<Area, String> {
    let ground = |x: i32, z: i32| Some(if (x + z) & 1 == 0 { 60 } else { 70 });
    let intents = builder::rasterize(request, &ground, MAX_BLOCKS)?;
    let mut area: Option<((i32, i32), (i32, i32))> = None;
    for pos in intents.keys() {
        let (cx, cz) = (pos[0] >> 4, pos[2] >> 4);
        area = Some(match area {
            None => ((cx, cz), (cx, cz)),
            Some(((x0, z0), (x1, z1))) => ((x0.min(cx), z0.min(cz)), (x1.max(cx), z1.max(cz))),
        });
    }
    let area = area.ok_or("the plan places no block")?;
    let ((x0, z0), (x1, z1)) = area;
    if i64::from(x1 - x0 + 1) * i64::from(z1 - z0 + 1) > MAX_CHUNKS {
        return Err(format!(
            "the build spans more than {MAX_CHUNKS} chunks: split it"
        ));
    }
    Ok(area)
}

/// `build-undo`'s argument: 1 when empty, else 1..=30.
pub(super) fn undo_steps(text: &str) -> Result<usize, String> {
    match text.trim() {
        "" => Ok(1),
        n => n
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=30).contains(n))
            .ok_or_else(|| format!("build-undo takes 1 to 30 steps, not {n}")),
    }
}

impl Game<'_> {
    /// `build JSON`: queued; it answers once done ([`Self::tick_builds`]).
    pub(super) fn build(&mut self, _state: &mut ServerState, text: &str, reply: Sender<String>) {
        let value: Value = match serde_json::from_str(text.trim()) {
            Ok(v) => v,
            Err(e) => {
                let _ =
                    reply.send(json!({ "error": format!("invalid build JSON: {e}") }).to_string());
                return;
            }
        };
        let ground = follows_ground(&value);
        let updates = value["updates"].as_bool().unwrap_or(false);
        let request: BuildRequest = match serde_json::from_value(value) {
            Ok(r) => r,
            Err(e) => {
                let _ =
                    reply.send(json!({ "error": format!("invalid build JSON: {e}") }).to_string());
                return;
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let sized = request.clone();
        std::thread::spawn(move || {
            let _ = tx.send(sized_area(&sized).map(|(a, regions)| (a, ground, regions)));
        });
        self.queue(Kind::Build(Box::new(request)), Phase::Sizing(rx), reply);
        JOBS.with_borrow_mut(|j| {
            if let Some(job) = j.back_mut() {
                job.updates = updates;
            }
        });
    }

    /// `build-undo [STEPS]`: queued after the builds before it; it puts back what the last builds replaced,
    /// once the chunks they changed are loaded again (a build lets go of the chunks it forced).
    pub(super) fn build_undo(&mut self, text: &str, reply: Sender<String>) {
        match undo_steps(text) {
            Ok(steps) => self.queue(
                Kind::Undo(steps),
                Phase::Waiting {
                    until: Instant::now(),
                },
                reply,
            ),
            Err(e) => {
                let _ = reply.send(json!({ "error": e }).to_string());
            }
        }
    }

    fn queue(&mut self, kind: Kind, phase: Phase, reply: Sender<String>) {
        JOBS.with_borrow_mut(|j| {
            j.push_back(Job {
                kind,
                reply,
                phase,
                area: None,
                ground: false,
                updates: false,
                forced: Vec::new(),
                started: Instant::now(),
                longest: Duration::ZERO,
                slowest: "",
                ticks: 0,
            })
        });
    }

    /// Forces the chunks of `area` that aren't loaded: the ones it forced.
    fn force_missing(&mut self, ((x0, z0), (x1, z1)): Area) -> Vec<(i32, i32)> {
        let mut forced = Vec::new();
        for x in x0..=x1 {
            for z in z0..=z1 {
                if self.world.chunks.contains_key(&(x, z))
                    || self.streaming.commanded().contains(&(x, z))
                {
                    continue;
                }
                self.streaming
                    .set_forced_area((x, z), (x, z), true, |_, _, changed| {
                        if changed {
                            forced.push((x, z));
                        }
                    });
            }
        }
        forced
    }

    /// Once a tick: the first job goes on for at most [`BUDGET`] of the game thread, then the next if time
    /// is left. A job answers when it is done.
    pub(super) fn tick_builds(&mut self) {
        let Some(mut job) = JOBS.with_borrow_mut(VecDeque::pop_front) else {
            return;
        };
        let until = Instant::now() + BUDGET;
        loop {
            let slice = Instant::now();
            let phase = job.phase.name();
            let step = self.as_console_in_overworld(|g| g.step_job(&mut job, until));
            if slice.elapsed() > job.longest {
                job.longest = slice.elapsed();
                job.slowest = phase;
            }
            job.ticks += 1;
            let finished = match step {
                Ok(None) => {
                    JOBS.with_borrow_mut(|j| j.push_front(job));
                    return;
                }
                Ok(Some(answer)) => answer,
                Err(e) => json!({ "error": e }),
            };
            self.end_job(job, finished);
            if Instant::now() >= until {
                return;
            }
            match JOBS.with_borrow_mut(VecDeque::pop_front) {
                Some(next) => job = next,
                None => return,
            }
        }
    }

    /// Lets go of the chunks a job forced and answers.
    fn end_job(&mut self, job: Job, mut answer: Value) {
        self.as_console_in_overworld(|g| {
            for &(x, z) in &job.forced {
                g.streaming
                    .set_forced_area((x, z), (x, z), false, |_, _, _| {});
            }
        });
        if let Some(o) = answer.as_object_mut()
            && !o.contains_key("error")
        {
            o.insert("ticks".into(), json!(job.ticks));
            o.insert(
                "longest_slice_ms".into(),
                json!(job.longest.as_secs_f64() * 1000.0),
            );
            o.insert("longest_slice_from".into(), json!(job.slowest));
            o.insert("seconds".into(), json!(job.started.elapsed().as_secs_f64()));
        }
        let _ = job.reply.send(answer.to_string());
    }

    /// Takes `job` as far as it goes before `until`: its answer once done, None while it isn't.
    fn step_job(&mut self, job: &mut Job, until: Instant) -> Result<Option<Value>, String> {
        loop {
            match &mut job.phase {
                Phase::Sizing(rx) => match rx.try_recv() {
                    Ok(sized) => {
                        let (area, ground, by_region) = sized?;
                        // A grid build goes region by region whatever its size (one region when small), so it
                        // has no limit of chunks or blocks.
                        if by_region && !ground {
                            let Kind::Build(request) = &job.kind else {
                                return Err("an undo has no regions".into());
                            };
                            job.area = Some(area);
                            job.phase = plan_regions_on_a_thread(request, area);
                            continue;
                        }
                        job.area = Some(area);
                        job.ground = ground;
                        job.forced = self.force_missing(area);
                        job.phase = Phase::Waiting {
                            until: Instant::now() + Duration::from_secs(60),
                        };
                    }
                    Err(TryRecvError::Empty) => return Ok(None),
                    Err(TryRecvError::Disconnected) => {
                        return Err("the build's sizing stopped".into());
                    }
                },
                Phase::Waiting { until: deadline } => {
                    if job.area.is_none() {
                        // An undo: its area is the builds it undoes, known now that the jobs before are done.
                        let Kind::Undo(steps) = job.kind else {
                            return Err("a build without its area".into());
                        };
                        let Some(area) = self.undo_area(steps) else {
                            return Err("nothing to undo".into());
                        };
                        job.area = Some(area);
                        job.forced = self.force_missing(area);
                        *deadline = Instant::now() + Duration::from_secs(60);
                    }
                    let ((x0, z0), (x1, z1)) = job.area.expect("set above");
                    let loaded = (x0..=x1)
                        .all(|x| (z0..=z1).all(|z| self.world.chunks.contains_key(&(x, z))));
                    if !loaded && Instant::now() < *deadline {
                        return Ok(None);
                    }
                    job.phase = match &job.kind {
                        Kind::Undo(steps) => {
                            // The merge of millions of blocks goes off the tick, as a plan does.
                            let popped = self.pop_undo(*steps)?;
                            let (tx, rx) = std::sync::mpsc::channel();
                            std::thread::spawn(move || {
                                let _ =
                                    tx.send(Ok(crate::game::builder_control::merge_undo(popped)));
                            });
                            Phase::Planning(rx)
                        }
                        Kind::Build(_) if job.ground => {
                            let chunks = (x0..=x1)
                                .flat_map(|x| (z0..=z1).map(move |z| (x, z)))
                                .collect();
                            Phase::Ground(chunks, HashMap::new())
                        }
                        Kind::Build(request) => plan_on_a_thread(request, HashMap::new()),
                    };
                }
                Phase::Ground(chunks, heights) => {
                    while let Some((cx, cz)) = chunks.pop() {
                        for x in cx * 16..cx * 16 + 16 {
                            for z in cz * 16..cz * 16 + 16 {
                                if let Some(y) = self.surface_y_at(x, z) {
                                    heights.insert((x, z), y);
                                }
                            }
                        }
                        if Instant::now() >= until {
                            return Ok(None);
                        }
                    }
                    let Kind::Build(request) = &job.kind else {
                        return Err("an undo reads no ground".into());
                    };
                    job.phase = plan_on_a_thread(request, std::mem::take(heights));
                }
                Phase::Planning(rx) => match rx.try_recv() {
                    Ok(planned) => {
                        let mut work = planned?;
                        work.updates = job.updates;
                        job.phase = Phase::Applying(work);
                    }
                    Err(TryRecvError::Empty) => return Ok(None),
                    Err(TryRecvError::Disconnected) => {
                        return Err("the build's planning stopped".into());
                    }
                },
                Phase::RegionPlanning(rx) => match rx.try_recv() {
                    Ok(planned) => {
                        let plan = planned?;
                        let total = ServerApply::total(plan.by, plan.ms, plan.request.dry_run);
                        if plan.regions.is_empty() {
                            return Ok(Some(self.finish_server_apply(total)));
                        }
                        job.forced = self.force_missing(plan.regions[0].0);
                        job.phase = Phase::Region {
                            plan,
                            index: 0,
                            stage: RegionStage::Waiting(Instant::now() + Duration::from_secs(60)),
                            total,
                        };
                    }
                    Err(TryRecvError::Empty) => return Ok(None),
                    Err(TryRecvError::Disconnected) => {
                        return Err("the build's planning stopped".into());
                    }
                },
                Phase::Region {
                    plan,
                    index,
                    stage,
                    total,
                } => match stage {
                    RegionStage::Waiting(deadline) => {
                        let ((x0, z0), (x1, z1)) = plan.regions[*index].0;
                        let loaded = (x0..=x1)
                            .all(|x| (z0..=z1).all(|z| self.world.chunks.contains_key(&(x, z))));
                        if !loaded && Instant::now() < *deadline {
                            return Ok(None);
                        }
                        let (tx, rx) = std::sync::mpsc::channel();
                        let (plan, i) = (Arc::clone(plan), *index);
                        std::thread::spawn(move || {
                            let _ = tx.send(grid_region_apply(
                                &plan.request,
                                &plan.grid,
                                &plan.cells,
                                &plan.regions[i].1,
                            ));
                        });
                        *stage = RegionStage::Planning(rx);
                    }
                    RegionStage::Planning(rx) => match rx.try_recv() {
                        Ok(planned) => {
                            let mut work = planned?;
                            work.updates = job.updates;
                            *stage = RegionStage::Applying(work);
                        }
                        Err(TryRecvError::Empty) => return Ok(None),
                        Err(TryRecvError::Disconnected) => {
                            return Err("the build's region planning stopped".into());
                        }
                    },
                    RegionStage::Applying(work) => {
                        if !self.apply_server_slice(work, until)? {
                            return Ok(None);
                        }
                        let RegionStage::Applying(done) =
                            std::mem::replace(stage, RegionStage::Waiting(Instant::now()))
                        else {
                            unreachable!("matched above");
                        };
                        total.absorb(done);
                        // This region's chunks go; the next region's come.
                        for (x, z) in std::mem::take(&mut job.forced) {
                            self.streaming
                                .set_forced_area((x, z), (x, z), false, |_, _, _| {});
                        }
                        *index += 1;
                        if *index == plan.regions.len() {
                            let total = std::mem::take(total);
                            let mut answer = self.finish_server_apply(total);
                            if let Some(o) = answer.as_object_mut() {
                                o.insert("regions".into(), json!(plan.regions.len()));
                            }
                            return Ok(Some(answer));
                        }
                        job.forced = self.force_missing(plan.regions[*index].0);
                        *stage = RegionStage::Waiting(Instant::now() + Duration::from_secs(60));
                    }
                },
                Phase::Applying(work) => {
                    if !self.apply_server_slice(work, until)? {
                        return Ok(None);
                    }
                    let Phase::Applying(work) =
                        std::mem::replace(&mut job.phase, Phase::Waiting { until })
                    else {
                        unreachable!("matched above");
                    };
                    return Ok(Some(self.finish_server_apply(work)));
                }
            }
            if Instant::now() >= until {
                return Ok(None);
            }
        }
    }
}

/// Plans a big `request` on a thread of its own: its grid once (on the GPU when it can), then its cells
/// with a block sorted into regions of [`REGION_CHUNKS`] chunks each way over `area`.
fn plan_regions_on_a_thread(request: &BuildRequest, area: Area) -> Phase {
    let (tx, rx) = std::sync::mpsc::channel();
    let request = request.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let planned = (|| {
            let flat = |_: i32, _: i32| None;
            let grid = horizon_client::builder::grid::grid_plan(&request, &flat)
                .ok_or("the build isn't one the grid plans")?;
            let (cells, by) = horizon_client::builder::grid::cells(&grid.plan);
            let rot = horizon_client::builder::normalize_rotation(request.rotation)?;
            let ((x0, z0), (x1, z1)) = area;
            let across = ((x1 - x0) / REGION_CHUNKS + 1, (z1 - z0) / REGION_CHUNKS + 1);
            let mut regions: Vec<(Area, Vec<u32>)> = (0..across.0 * across.1)
                .map(|r| {
                    let (rx, rz) = (
                        x0 + (r % across.0) * REGION_CHUNKS,
                        z0 + (r / across.0) * REGION_CHUNKS,
                    );
                    (
                        (
                            (rx, rz),
                            (
                                (rx + REGION_CHUNKS - 1).min(x1),
                                (rz + REGION_CHUNKS - 1).min(z1),
                            ),
                        ),
                        Vec::new(),
                    )
                })
                .collect();
            for (i, &v) in cells.iter().enumerate() {
                if v == 0 {
                    continue;
                }
                let p = grid.world_pos(&request, rot, i);
                let (rx, rz) = (
                    ((p[0] >> 4) - x0) / REGION_CHUNKS,
                    ((p[2] >> 4) - z0) / REGION_CHUNKS,
                );
                regions[(rx + rz * across.0) as usize].1.push(i as u32);
            }
            regions.retain(|r| !r.1.is_empty());
            Ok(Arc::new(RegionPlan {
                request,
                grid,
                cells,
                regions,
                by,
                ms: started.elapsed().as_secs_f64() * 1000.0,
            }))
        })();
        let _ = tx.send(planned);
    });
    Phase::RegionPlanning(rx)
}

/// Plans `request` on a thread of its own, on the ground read before.
fn plan_on_a_thread(request: &BuildRequest, heights: HashMap<(i32, i32), i32>) -> Phase {
    let (tx, rx) = std::sync::mpsc::channel();
    let request = request.clone();
    std::thread::spawn(move || {
        let ground = |x: i32, z: i32| heights.get(&(x, z)).copied();
        let _ = tx.send(plan_server_build(&request, &ground, MAX_BLOCKS));
    });
    Phase::Planning(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_waits_for_the_chunks_of_its_shapes() {
        let request: BuildRequest = serde_json::from_value(json!({
            "origin": [0, 0, 0],
            "ops": [
                { "op": "road", "points": [[0, 0], [40, 0]], "width": 3, "block": "stone" },
                { "op": "box", "from": [-20, 70, 5], "to": [-17, 72, 8], "block": "stone" }
            ]
        }))
        .unwrap();
        assert_eq!(chunk_area(&request).unwrap(), ((-2, -1), (2, 0)));
        let flatten: BuildRequest = serde_json::from_value(json!({
            "ops": [{ "op": "terraform", "from": [30, 0, 0], "to": [45, 0, 40], "action": "flatten" }]
        }))
        .unwrap();
        assert_eq!(chunk_area(&flatten).unwrap(), ((1, 0), (2, 2)));
        let huge: BuildRequest = serde_json::from_value(json!({
            "ops": [{ "op": "box", "from": [0, 64, 0], "to": [1000, 64, 0], "block": "stone" },
                    { "op": "box", "from": [0, 64, 1000], "to": [0, 64, 1000], "block": "stone" }]
        }))
        .unwrap();
        // Boxes the grid plans: sized from its frame, any size (it goes region by region).
        assert_eq!(sized_area(&huge).unwrap(), (((0, 0), (62, 62)), true));
        // Blocks the grid doesn't plan (a road) past the limit: refused.
        let long_road: BuildRequest = serde_json::from_value(json!({
            "ops": [{ "op": "road", "points": [[0, 0], [1000, 0], [1000, 1000]], "width": 3, "block": "stone" }]
        }))
        .unwrap();
        assert!(chunk_area(&long_road).is_err());
    }

    #[test]
    fn a_plan_on_its_thread_is_the_plan_here() {
        let request: BuildRequest = serde_json::from_value(json!({
            "origin": [3, 0, -7], "rotation": 90,
            "ops": [
                { "op": "road", "points": [[0, 0], [30, 12]], "width": 3, "block": "stone" },
                { "op": "sphere", "center": [5, 80, 5], "radius": 6, "block": "glass" },
                { "op": "set", "pos": [1, 70, 1], "block": "oak_stairs[facing=north]" }
            ]
        }))
        .unwrap();
        let heights: HashMap<(i32, i32), i32> = (-40i32..60)
            .flat_map(|x| (-40i32..60).map(move |z| ((x, z), 60 + (x * 7 + z * 3).rem_euclid(9))))
            .collect();
        let here =
            plan_server_build(&request, &|x, z| heights.get(&(x, z)).copied(), MAX_BLOCKS).unwrap();
        let Phase::Planning(rx) = plan_on_a_thread(&request, heights.clone()) else {
            panic!("a plan goes to its thread");
        };
        let there = rx.recv().unwrap().unwrap();
        assert!(!here.outline().is_empty());
        assert_eq!(here.outline(), there.outline());
    }

    #[test]
    fn roads_and_terraforming_read_the_ground() {
        assert!(follows_ground(&json!({ "ops": [{ "op": "road" }] })));
        assert!(follows_ground(
            &json!({ "ops": [{ "op": "repeat", "ops": [{ "op": "terraform" }] }] })
        ));
        assert!(!follows_ground(
            &json!({ "ops": [{ "op": "box", "block": "road" }] })
        ));
    }

    #[test]
    fn an_undo_puts_back_what_the_oldest_build_found() {
        use crate::game::builder_control::merge_undo;
        let stone = |p: [i32; 3]| (p, "minecraft:stone".to_owned());
        let one = merge_undo(vec![vec![stone([0, 0, 0]), stone([1, 0, 0])]]);
        assert_eq!(one.restores(), [stone([0, 0, 0]), stone([1, 0, 0])]);
        // Newest first: the older build found dirt at [0, 0, 0] before the newer one put stone there.
        let two = merge_undo(vec![
            vec![([0, 0, 0], "minecraft:stone".to_owned())],
            vec![([0, 0, 0], "minecraft:dirt".to_owned()), stone([5, 0, 0])],
        ]);
        assert_eq!(
            two.restores(),
            [([0, 0, 0], "minecraft:dirt".to_owned()), stone([5, 0, 0])]
        );
    }

    #[test]
    fn undo_takes_one_to_thirty_steps() {
        assert_eq!(undo_steps(""), Ok(1));
        assert_eq!(undo_steps(" 3 "), Ok(3));
        assert!(undo_steps("0").is_err());
        assert!(undo_steps("31").is_err());
        assert!(undo_steps("all").is_err());
    }
}
