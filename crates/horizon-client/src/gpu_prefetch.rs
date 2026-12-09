//! Which chunks the players will reach next, for the GPU to compute their terrain ahead
//! (docs/design/server-content-delivery.md §8.3). The tick only hands over where the players
//! are ([`Sighting`]); the GPU's thread keeps their tracks and predicts from them, so a wrong
//! guess costs GPU time and nothing else: the workers take the GPU's answers only for the
//! chunks they generate.
use horizon_core::position::ChunkPos;
use std::collections::{HashMap, VecDeque};

/// Where one player is, at one tick.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    /// Stable for the player while it stays (its connection).
    pub id: u32,
    pub x: f64,
    pub z: f64,
    /// The chunks generated around it: those within this many chunks (Chebyshev) are the
    /// workers' already, so the predicted ones start past it.
    pub reach: i32,
}

/// How long ahead the GPU computes, by default: `HORIZON_GPU_LEAD_SECONDS` (`server.toml`'s
/// `[gpu] lead_seconds`) changes it. A batch takes about 15 ms in play, but the workers reach a
/// chunk before the player does: 20 bots flying at 15 blocks a second took 80 % of their chunks
/// from the GPU with 6 s (about 340 MB of answers waiting), 64 % with 3 s (about 210 MB). The
/// RAM cap (`HORIZON_GPU_RAM_MB`) bounds it either way.
pub const LEAD_SECONDS: f64 = 10.0;

/// The lead the server runs with: `HORIZON_GPU_LEAD_SECONDS` when set (1 to 60), else
/// [`LEAD_SECONDS`].
pub fn lead_seconds() -> f64 {
    std::env::var("HORIZON_GPU_LEAD_SECONDS")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| (1.0..=60.0).contains(s))
        .unwrap_or(LEAD_SECONDS)
}
/// Slower than this (blocks a second) is standing still: the ring around it is enough.
const MIN_SPEED: f64 = 1.0;
/// The cone's half-angle, and its width after a turn.
const HALF_ANGLE: f64 = 30.0;
const TURNING_HALF_ANGLE: f64 = 50.0;
/// A turn: the direction over the last second against the one before it.
const TURN: f64 = 20.0;
/// The farthest prediction, in chunks past the reach.
const MAX_AHEAD: i32 = 64;
/// How much history a track keeps (seconds).
const HISTORY: f64 = 2.5;

#[derive(Default)]
struct Track {
    /// (seconds, x, z), oldest first.
    samples: VecDeque<(f64, f64, f64)>,
}

impl Track {
    /// The position about `ago` seconds before the newest sample, if the track reaches back
    /// at least half that.
    fn back(&self, ago: f64) -> Option<(f64, f64, f64)> {
        let &(now, ..) = self.samples.back()?;
        let at = now - ago;
        let found = self
            .samples
            .iter()
            .rev()
            .find(|s| s.0 <= at)
            .or_else(|| self.samples.front())?;
        (now - found.0 >= ago / 2.0).then_some(*found)
    }

    /// The velocity (blocks a second) over the `span` seconds ending `ago` seconds back.
    fn velocity(&self, ago: f64, span: f64) -> Option<(f64, f64)> {
        let end = if ago == 0.0 {
            *self.samples.back()?
        } else {
            self.back(ago)?
        };
        let start = self.back(ago + span)?;
        let dt = end.0 - start.0;
        (dt > 0.0).then(|| ((end.1 - start.1) / dt, (end.2 - start.2) / dt))
    }
}

/// The players' tracks, and what they predict.
pub struct Predictor {
    /// Seconds ahead.
    lead: f64,
    tracks: HashMap<u32, Track>,
    /// The players' chunks and how far their predictions reach, from the last snapshot.
    reach: Vec<(i32, i32, i32)>,
}

impl Default for Predictor {
    fn default() -> Self {
        Self::with_lead(LEAD_SECONDS)
    }
}

impl Predictor {
    pub fn with_lead(lead: f64) -> Self {
        Self {
            lead,
            tracks: HashMap::new(),
            reach: Vec::new(),
        }
    }

    /// Takes the players' positions at `now` (seconds) and returns the chunks to compute,
    /// soonest reached first, each once.
    pub fn predict(&mut self, now: f64, players: &[Sighting]) -> Vec<ChunkPos> {
        self.tracks
            .retain(|id, _| players.iter().any(|p| p.id == *id));
        self.reach.clear();
        let mut soonest: HashMap<ChunkPos, f64> = HashMap::new();
        for p in players {
            let track = self.tracks.entry(p.id).or_default();
            if track.samples.back().is_some_and(|s| s.0 >= now) {
                continue; // twice in one snapshot's time
            }
            track.samples.push_back((now, p.x, p.z));
            while track.samples.front().is_some_and(|s| s.0 < now - HISTORY) {
                track.samples.pop_front();
            }
            let (cx, cz) = ((p.x.floor() as i32) >> 4, (p.z.floor() as i32) >> 4);
            let Some((vx, vz)) = track.velocity(0.0, 1.0) else {
                self.reach.push((cx, cz, p.reach));
                continue;
            };
            let speed = vx.hypot(vz);
            if speed < MIN_SPEED {
                self.reach.push((cx, cz, p.reach));
                continue;
            }
            let half = match track.velocity(1.0, 1.0) {
                Some((px, pz)) if angle(vx, vz, px, pz) > TURN => TURNING_HALF_ANGLE,
                _ => HALF_ANGLE,
            };
            let ahead = ((speed * self.lead / 16.0).ceil() as i32).clamp(2, MAX_AHEAD);
            let far = p.reach + ahead;
            self.reach.push((cx, cz, far));
            for dz in -far..=far {
                for dx in -far..=far {
                    if dx.abs().max(dz.abs()) <= p.reach {
                        continue;
                    }
                    let (bx, bz) = (
                        f64::from(cx + dx) * 16.0 + 8.0 - p.x,
                        f64::from(cz + dz) * 16.0 + 8.0 - p.z,
                    );
                    if angle(vx, vz, bx, bz) > half {
                        continue;
                    }
                    let when = bx.hypot(bz) / speed;
                    let slot = soonest
                        .entry(ChunkPos::new(cx + dx, cz + dz))
                        .or_insert(f64::INFINITY);
                    *slot = slot.min(when);
                }
            }
        }
        let mut order: Vec<(f64, ChunkPos)> = soonest.into_iter().map(|(c, t)| (t, c)).collect();
        order.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| (a.1.x, a.1.z).cmp(&(b.1.x, b.1.z)))
        });
        order.into_iter().map(|(_, c)| c).collect()
    }

    /// Whether `chunk` lies past every player's prediction (with a margin): what was computed
    /// for it is done with.
    pub fn passed(&self, chunk: ChunkPos) -> bool {
        const MARGIN: i32 = 8;
        !self
            .reach
            .iter()
            .any(|&(x, z, far)| (chunk.x - x).abs().max((chunk.z - z).abs()) <= far + MARGIN)
    }
}

/// The angle between two directions, in degrees.
fn angle(ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    let (la, lb) = (ax.hypot(az), bx.hypot(bz));
    if la == 0.0 || lb == 0.0 {
        return 180.0;
    }
    ((ax * bx + az * bz) / (la * lb))
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(
        p: &mut Predictor,
        id: u32,
        from: (f64, f64),
        velocity: (f64, f64),
        seconds: f64,
    ) -> Vec<ChunkPos> {
        let mut out = Vec::new();
        let mut t = 0.0;
        while t <= seconds {
            let s = Sighting {
                id,
                x: from.0 + velocity.0 * t,
                z: from.1 + velocity.1 * t,
                reach: 6,
            };
            out = p.predict(t, &[s]);
            t += 0.05;
        }
        out
    }

    #[test]
    fn a_player_flying_east_gets_the_chunks_east_past_its_reach() {
        let mut p = Predictor::default();
        // An elytra's 30 blocks a second, eastward.
        let chunks = walk(&mut p, 1, (8.0, 8.0), (30.0, 0.0), 2.0);
        assert!(!chunks.is_empty());
        let (cx, cz) = (((8.0 + 60.0) as i32) >> 4, 0);
        for c in &chunks {
            assert!(c.x - cx > 6, "{c:?} inside the reach or behind");
            assert!((c.z - cz).abs() <= c.x - cx, "{c:?} outside the cone");
        }
        // Nearest first.
        assert!(chunks[0].x - cx <= 8);
        assert!(
            chunks.iter().any(|c| c.x - cx > 12),
            "not far enough for an elytra"
        );
    }

    #[test]
    fn a_player_standing_still_gets_nothing() {
        let mut p = Predictor::default();
        assert!(walk(&mut p, 1, (100.0, -40.0), (0.0, 0.0), 2.0).is_empty());
        assert!(!p.passed(ChunkPos::new(6, -3)));
        assert!(p.passed(ChunkPos::new(60, -3)));
    }

    #[test]
    fn two_players_share_the_chunks_and_a_gone_player_is_forgotten() {
        let mut p = Predictor::default();
        let mut last = Vec::new();
        let mut t = 0.0;
        while t <= 2.0 {
            let a = Sighting {
                id: 1,
                x: 4.3 * t,
                z: 0.0,
                reach: 4,
            };
            let b = Sighting {
                id: 2,
                x: 4.3 * t,
                z: 20.0,
                reach: 4,
            };
            last = p.predict(t, &[a, b]);
            t += 0.05;
        }
        let unique: std::collections::HashSet<_> = last.iter().collect();
        assert_eq!(unique.len(), last.len(), "a chunk asked twice");
        p.predict(t, &[]);
        assert!(p.tracks.is_empty());
    }
}
