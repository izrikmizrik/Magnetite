//! `build JSON` and `build-undo [STEPS]` on the control endpoint: the game MCP's builder
//! (`horizon_client::builder`, the same JSON as `horizon-ctl build`) for a dedicated server, so an agent
//! builds through `POST /api/v1/world/build` or the server's MCP without a player in the world. It is the
//! game's own build (`runtime/builder_control.rs`) run in the overworld as an operator: roads and
//! terraforming read the ground, stairs and doors turn with a rotated build, a chunk that isn't loaded is
//! skipped and counted, and the blocks a build replaced go on an undo stack (30 builds) until the server
//! stops. Survival's item checks don't apply: the console builds.
//!
//! A server nobody plays on keeps no chunk loaded, so a build first forces the chunks of its area that
//! aren't (as `/forceload add` does), waits for them over the next ticks (a minute at most), builds and lets
//! them go again; the reply comes then. Chunks someone else forced stay forced.

use super::{Game, ServerState};
use horizon_client::builder::{self, BuildRequest, MAX_BUILD_BLOCKS};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// The most chunks one build may wait for.
const MAX_CHUNKS: i64 = 32 * 32;

/// What waits for its chunks.
enum Job {
    Build(BuildRequest),
    /// Undoing the last builds: the chunks they changed may have gone since.
    Undo(usize),
}

/// A build or an undo waiting for its chunks.
struct Waiting {
    job: Job,
    reply: Sender<String>,
    /// The chunks this build forced, to let go of after.
    forced: Vec<(i32, i32)>,
    area: ((i32, i32), (i32, i32)),
    until: Instant,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
}

/// The chunks a request touches, `(x0, z0)..=(x1, z1)`: its shapes on a made-up ground, since only their
/// height follows the real one. The ground is a checkerboard, so flattening and smoothing change every
/// column of their area, as they would on real, uneven ground.
pub(super) fn chunk_area(request: &BuildRequest) -> Result<((i32, i32), (i32, i32)), String> {
    let ground = |x: i32, z: i32| Some(if (x + z) & 1 == 0 { 60 } else { 70 });
    let intents = builder::rasterize(request, &ground, MAX_BUILD_BLOCKS)?;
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
    /// `build JSON`: the build, or with `dry_run` what it would place. Answers now when its chunks are
    /// loaded, else once they are ([`Self::tick_builds`]).
    pub(super) fn build(&mut self, _state: &mut ServerState, text: &str, reply: Sender<String>) {
        let answer = |v: Value| {
            let _ = reply.send(v.to_string());
        };
        let request: BuildRequest = match serde_json::from_str(text.trim()) {
            Ok(r) => r,
            Err(e) => return answer(json!({ "error": format!("invalid build JSON: {e}") })),
        };
        let area = match chunk_area(&request) {
            Ok(a) => a,
            Err(e) => return answer(json!({ "error": e })),
        };
        self.when_loaded(Job::Build(request), area, reply);
    }

    /// Runs `job` now when `area` is loaded, else forces its missing chunks and runs it once they came.
    fn when_loaded(&mut self, job: Job, area: ((i32, i32), (i32, i32)), reply: Sender<String>) {
        let forced = self.as_console_in_overworld(|g| g.force_missing(area));
        if forced.is_empty() {
            let _ = reply.send(self.run_job(job).to_string());
            return;
        }
        WAITING.with_borrow_mut(|w| {
            w.push(Waiting {
                job,
                reply,
                forced,
                area,
                until: Instant::now() + Duration::from_secs(60),
            })
        });
    }

    fn run_job(&mut self, job: Job) -> Value {
        let done = match job {
            Job::Build(request) => self.as_console_in_overworld(|g| g.build_on_server(request)),
            Job::Undo(steps) => self.as_console_in_overworld(|g| g.undo_on_server(steps)),
        };
        done.unwrap_or_else(|e| json!({ "error": e }))
    }

    /// Forces the chunks of `area` that aren't loaded: the ones it forced.
    fn force_missing(&mut self, ((x0, z0), (x1, z1)): ((i32, i32), (i32, i32))) -> Vec<(i32, i32)> {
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

    /// Once a tick: the builds whose chunks came (or whose minute is up) run, answer, and let go of the
    /// chunks they forced.
    pub(super) fn tick_builds(&mut self) {
        let all: Vec<Waiting> = WAITING.with_borrow_mut(std::mem::take);
        if all.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut due = Vec::new();
        let mut wait = Vec::new();
        for b in all {
            let ((x0, z0), (x1, z1)) = b.area;
            let loaded = self.as_console_in_overworld(|g| {
                (x0..=x1).all(|x| (z0..=z1).all(|z| g.world.chunks.contains_key(&(x, z))))
            });
            if loaded || now > b.until {
                due.push(b);
            } else {
                wait.push(b);
            }
        }
        WAITING.with_borrow_mut(|w| w.extend(wait));
        for b in due {
            let reply = self.run_job(b.job);
            self.as_console_in_overworld(|g| {
                for (x, z) in &b.forced {
                    g.streaming
                        .set_forced_area((*x, *z), (*x, *z), false, |_, _, _| {});
                }
            });
            let _ = b.reply.send(reply.to_string());
        }
    }

    /// `build-undo [STEPS]`: puts back what the last builds replaced, once the chunks they changed are
    /// loaded again (a build lets go of the chunks it forced).
    pub(super) fn build_undo(&mut self, text: &str, reply: Sender<String>) {
        let steps = match undo_steps(text) {
            Ok(n) => n,
            Err(e) => {
                let _ = reply.send(json!({ "error": e }).to_string());
                return;
            }
        };
        match self.as_console_in_overworld(|g| g.undo_area(steps)) {
            Some(area) => self.when_loaded(Job::Undo(steps), area, reply),
            // Nothing to undo, or only blocks it didn't change: it says which.
            None => {
                let _ = reply.send(self.run_job(Job::Undo(steps)).to_string());
            }
        }
    }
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
        assert!(chunk_area(&huge).is_err());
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
