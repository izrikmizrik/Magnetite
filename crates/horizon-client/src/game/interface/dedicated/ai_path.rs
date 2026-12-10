//! The AI player's way to a spot: A* over the blocks a player can stand in, moving as its body does (a step
//! across, one up with a jump, down as far as `DROP` blocks), so a walk goes round a wall or a build instead of
//! into it. Pure: the caller says which blocks stop a body.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// How far down it drops on its own (its body's `DROP`).
const DROP: i32 = 3;
/// The most cells a search looks at before it gives the nearest it found.
const SEARCHED: usize = 6000;

/// Whether a body stands at feet cell `p`: two free cells, ground under.
pub(super) fn standable(p: [i32; 3], solid: &dyn Fn(i32, i32, i32) -> bool) -> bool {
    !solid(p[0], p[1], p[2]) && !solid(p[0], p[1] + 1, p[2]) && solid(p[0], p[1] - 1, p[2])
}

/// The cells it may stand in next from `p`, and what each step costs (a climb or a drop a little more).
fn steps(p: [i32; 3], solid: &dyn Fn(i32, i32, i32) -> bool) -> Vec<([i32; 3], u32)> {
    let mut out = Vec::new();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let (x, z) = (p[0] + dx, p[2] + dz);
        let level = [x, p[1], z];
        if standable(level, solid) {
            out.push((level, 10));
            continue;
        }
        // One up: a jump needs room over its head where it stands.
        let up = [x, p[1] + 1, z];
        if standable(up, solid) && !solid(p[0], p[1] + 2, p[2]) {
            out.push((up, 14));
            continue;
        }
        // Down: off the edge, as far as it drops, the column free.
        if solid(x, p[1], z) || solid(x, p[1] + 1, z) {
            continue;
        }
        for d in 1..=DROP {
            let down = [x, p[1] - d, z];
            if solid(x, down[1], z) {
                break;
            }
            if standable(down, solid) {
                out.push((down, 10 + 2 * d as u32));
                break;
            }
        }
    }
    out
}

fn guess(a: [i32; 3], b: [i32; 3]) -> u32 {
    (((a[0] - b[0]).abs() + (a[2] - b[2]).abs()) * 10 + (a[1] - b[1]).abs() * 12) as u32
}

/// The cells from `from` (not in it) to `to`, or to the nearest it could reach of it when `to` can't be (None:
/// no step at all gets nearer). `from` is the cell of its feet.
pub(super) fn route(
    from: [i32; 3],
    to: [i32; 3],
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Option<Vec<[i32; 3]>> {
    let mut open = BinaryHeap::new();
    let mut came: HashMap<[i32; 3], [i32; 3]> = HashMap::new();
    let mut cost: HashMap<[i32; 3], u32> = HashMap::new();
    cost.insert(from, 0);
    open.push(Reverse((guess(from, to), from)));
    let mut best = (guess(from, to), from);
    let mut searched = 0;
    while let Some(Reverse((_, p))) = open.pop() {
        if p == to {
            best = (0, p);
            break;
        }
        searched += 1;
        if searched > SEARCHED {
            break;
        }
        let here = cost[&p];
        for (q, c) in steps(p, solid) {
            let total = here + c;
            if cost.get(&q).is_some_and(|&old| old <= total) {
                continue;
            }
            cost.insert(q, total);
            came.insert(q, p);
            let h = guess(q, to);
            if h < best.0 {
                best = (h, q);
            }
            open.push(Reverse((total + h, q)));
        }
    }
    if best.1 == from {
        return None;
    }
    let mut way = vec![best.1];
    while let Some(&p) = came.get(way.last()?) {
        if p == from {
            break;
        }
        way.push(p);
    }
    way.reverse();
    Some(way)
}

/// The solid neighbour of `p` a hand at `eye` places `p` against: one whose face toward `p` the eye sees (it
/// is on `p`'s side of that face, as a player's click needs), the one most face-on first. None: no such face.
pub(super) fn visible_support(
    p: [i32; 3],
    eye: [f64; 3],
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Option<[i32; 3]> {
    let c = [
        f64::from(p[0]) + 0.5,
        f64::from(p[1]) + 0.5,
        f64::from(p[2]) + 0.5,
    ];
    let mut best: Option<(f64, [i32; 3])> = None;
    for k in 0..3 {
        for s in [-1, 1] {
            let mut d = [0; 3];
            d[k] = s;
            if !solid(p[0] + d[0], p[1] + d[1], p[2] + d[2]) {
                continue;
            }
            // The face between p and its neighbour, and how far the eye is out in front of it (toward p).
            let ahead = (eye[k] - (c[k] + f64::from(s) * 0.5)) * f64::from(-s);
            if ahead > 0.0 && best.is_none_or(|(a, _)| ahead > a) {
                best = Some((ahead, d));
            }
        }
    }
    best.map(|(_, d)| d)
}

/// Where to stand to place `block` by hand: a spot its eye reaches it from (`reach`), its body clear of the
/// block and of every block of the build still to come (`taken`), nearest to `feet`. None: no such spot near.
pub(super) fn build_spot(
    block: [i32; 3],
    feet: [f64; 3],
    reach: f64,
    taken: &dyn Fn([i32; 3]) -> bool,
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Option<[i32; 3]> {
    let c = [
        f64::from(block[0]) + 0.5,
        f64::from(block[1]) + 0.5,
        f64::from(block[2]) + 0.5,
    ];
    let mut best: Option<(f64, [i32; 3])> = None;
    for dx in -3..=3 {
        for dz in -3..=3 {
            if dx == 0 && dz == 0 {
                continue;
            }
            for dy in -4..=1 {
                let p = [block[0] + dx, block[1] + dy, block[2] + dz];
                if !standable(p, solid) || taken(p) || taken([p[0], p[1] + 1, p[2]]) {
                    continue;
                }
                let eye = [
                    f64::from(p[0]) + 0.5,
                    f64::from(p[1]) + 1.62,
                    f64::from(p[2]) + 0.5,
                ];
                let far = (0..3).map(|k| (c[k] - eye[k]).powi(2)).sum::<f64>().sqrt();
                if far > reach - 0.3 || visible_support(block, eye, solid).is_none() {
                    continue;
                }
                let walk = ((eye[0] - feet[0]).powi(2) + (eye[2] - feet[2]).powi(2)).sqrt()
                    + (f64::from(p[1]) - feet[1]).abs() * 2.0;
                if best.is_none_or(|(w, _)| walk < w) {
                    best = Some((walk, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_clicks_a_face_it_sees() {
        // The block over p is solid, and the one under: from above the top face of the one under is seen,
        // from below the bottom face of the one over.
        let both = |x: i32, y: i32, z: i32| (x, z) == (0, 0) && (y == 63 || y == 65);
        assert_eq!(
            visible_support([0, 64, 0], [0.5, 66.6, 2.5], &both),
            Some([0, -1, 0])
        );
        assert_eq!(
            visible_support([0, 64, 0], [0.5, 63.6, 2.5], &both),
            Some([0, 1, 0])
        );
        // Only the one under, and the eye below its top: no face to click.
        let under = |x: i32, y: i32, z: i32| (x, z) == (0, 0) && y == 63;
        assert_eq!(visible_support([0, 64, 0], [3.5, 63.62, 0.5], &under), None);
    }

    #[test]
    fn it_stands_within_reach_and_off_the_build() {
        let ground = |_x: i32, y: i32, _z: i32| y <= 63;
        // A wall to come along x 0..=4 at z 0, y 64..=66: never a spot in its cells.
        let wall = |p: [i32; 3]| (0..=4).contains(&p[0]) && p[2] == 0 && (64..=66).contains(&p[1]);
        // Its first layer stands: the block over it has a face to be placed against.
        let ground =
            |x: i32, y: i32, z: i32| y <= 63 || ((0..=4).contains(&x) && z == 0 && y == 64);
        let spot = build_spot([2, 65, 0], [2.5, 64.0, 0.5], 4.5, &wall, &ground).unwrap();
        assert!(
            !wall(spot) && !wall([spot[0], spot[1] + 1, spot[2]]),
            "{spot:?}"
        );
        assert_eq!(spot[1], 64);
        assert!(
            (spot[2]).abs() >= 1 && (spot[0] - 2).abs() <= 1,
            "beside it, near where it stood: {spot:?}"
        );
        // Out of reach everywhere (a block high up): none.
        assert_eq!(
            build_spot([2, 80, 0], [2.5, 64.0, 0.5], 4.5, &wall, &ground),
            None
        );
    }

    #[test]
    fn it_goes_round_a_wall() {
        // Ground at y 63, a wall at x 3 from z -2 to 2, three high.
        let solid =
            |x: i32, y: i32, z: i32| y <= 63 || (x == 3 && (-2..=2).contains(&z) && y <= 66);
        let way = route([0, 64, 0], [6, 64, 0], &solid).unwrap();
        assert_eq!(way.last(), Some(&[6, 64, 0]));
        assert!(
            way.iter().all(|p| !(p[0] == 3 && (-2..=2).contains(&p[2]))),
            "{way:?}"
        );
        // Every step a neighbour of the last.
        let mut at = [0, 64, 0];
        for p in &way {
            assert_eq!(
                (p[0] - at[0]).abs() + (p[2] - at[2]).abs(),
                1,
                "{at:?} to {p:?}"
            );
            at = *p;
        }
    }

    #[test]
    fn it_climbs_one_and_drops_three_but_no_more() {
        // A step of one at x 2: up it goes.
        let step = |x: i32, y: i32, _z: i32| y <= 63 || (x >= 2 && y <= 64);
        assert_eq!(
            route([0, 64, 0], [3, 65, 0], &step).unwrap(),
            vec![[1, 64, 0], [2, 65, 0], [3, 65, 0]]
        );
        // A wall of two: no way up, so the nearest it gets.
        let wall = |x: i32, y: i32, _z: i32| y <= 63 || (x >= 2 && y <= 65);
        assert_eq!(
            route([0, 64, 0], [3, 66, 0], &wall).unwrap().last(),
            Some(&[1, 64, 0])
        );
        // A drop of three it takes, of four it doesn't.
        let pit =
            |d: i32| move |x: i32, y: i32, _z: i32| if x >= 2 { y <= 63 - d } else { y <= 63 };
        assert_eq!(
            route([0, 64, 0], [3, 61, 0], &pit(3)).unwrap().last(),
            Some(&[3, 61, 0])
        );
        assert_eq!(
            route([0, 64, 0], [3, 60, 0], &pit(4)).unwrap().last(),
            Some(&[1, 64, 0])
        );
    }

    #[test]
    fn nowhere_to_go_is_none() {
        // Boxed in.
        let boxed = |x: i32, y: i32, z: i32| y <= 63 || (x, z) != (0, 0);
        assert_eq!(route([0, 64, 0], [5, 64, 0], &boxed), None);
    }
}
