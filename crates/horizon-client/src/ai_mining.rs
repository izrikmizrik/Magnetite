//! The AI player's mining: where its pickaxe goes next and whether that is safe. Pure: the caller reads the
//! world (`Probe`), the body digs.
//!
//! - A *staircase* down to a level: two blocks dug ahead and one down a step, so it walks down (and back up)
//!   without jumping or falling.
//! - A *branch mine* at a level: a 1×2 main tunnel, side branches every few blocks, torches every so many
//!   blocks on the wall, so mobs don't spawn behind it.
//! - *Safety* before a block breaks: what is behind and above it (lava, water, falling sand or gravel, a
//!   drop), so it doesn't flood, burn or bury itself; a block that isn't safe is left, or sealed first.
//! - *Ores* it knows of: the nearest worth the detour.
//!
//! Underground its sight rays see little: ore sits inside the stone. So it knows what a player knows, no
//! more: a block is known once it is *exposed*: next to air it has been near (`Known::reveal` when it breaks
//! one, the neighbours of the new air). No x-ray. Ores it found it follows as a vein; the way back is its own
//! tunnel (`Known::way_back`, over air it knows).

/// What the miner needs to know of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Air,
    Solid,
    /// Sand, red sand, gravel, concrete powder: falls when what holds it goes.
    Falling,
    Lava,
    Water,
    /// Bedrock and the like: no pickaxe breaks it.
    Unbreakable,
}

/// How the world looks to the miner.
pub trait Probe {
    fn cell(&self, p: [i32; 3]) -> Cell;
}

impl<F: Fn([i32; 3]) -> Cell> Probe for F {
    fn cell(&self, p: [i32; 3]) -> Cell {
        self(p)
    }
}

/// A horizontal heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heading {
    North,
    South,
    East,
    West,
}

impl Heading {
    pub fn step(self) -> [i32; 3] {
        match self {
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::East => [1, 0, 0],
            Self::West => [-1, 0, 0],
        }
    }
    /// Its left and right.
    pub fn sides(self) -> [Heading; 2] {
        match self {
            Self::North | Self::South => [Self::West, Self::East],
            Self::East | Self::West => [Self::North, Self::South],
        }
    }
}

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Why a block isn't safe to break.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Danger {
    /// Lava or water next to it would flow in.
    Liquid([i32; 3], Cell),
    /// Sand or gravel above would fall in.
    Falls([i32; 3]),
    /// It can't break it.
    Unbreakable,
}

/// Whether breaking `p` lets something in: liquid on any side but the miner's, falling blocks above.
/// `from` is where the miner stands (its side is open already).
pub fn danger(world: &impl Probe, p: [i32; 3], from: [i32; 3]) -> Option<Danger> {
    match world.cell(p) {
        Cell::Unbreakable => return Some(Danger::Unbreakable),
        Cell::Lava | Cell::Water => return Some(Danger::Liquid(p, world.cell(p))),
        _ => {}
    }
    for d in [
        [1, 0, 0],
        [-1, 0, 0],
        [0, 1, 0],
        [0, -1, 0],
        [0, 0, 1],
        [0, 0, -1],
    ] {
        let q = add(p, d);
        if q == from {
            continue;
        }
        let c = world.cell(q);
        if matches!(c, Cell::Lava | Cell::Water) {
            return Some(Danger::Liquid(q, c));
        }
    }
    let above = add(p, [0, 1, 0]);
    (world.cell(above) == Cell::Falling).then_some(Danger::Falls(above))
}

/// One thing the miner does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dig {
    /// Break this block.
    Break([i32; 3]),
    /// Step to this foot position.
    Walk([i32; 3]),
    /// A torch on this wall block's face toward `at` (where the torch goes).
    Torch { wall: [i32; 3], at: [i32; 3] },
}

/// A staircase from `feet` down to `level` along `heading`: per step, the two blocks ahead at head and feet
/// height and the one below them, then a step down. It stops above `level`'s floor.
pub fn staircase(feet: [i32; 3], heading: Heading, level: i32) -> Vec<Dig> {
    let mut out = Vec::new();
    let mut at = feet;
    while at[1] > level {
        let ahead = add(at, heading.step());
        // Head room for walking down: the block at its head height ahead, then the two at the new step.
        out.push(Dig::Break(add(ahead, [0, 1, 0])));
        out.push(Dig::Break(ahead));
        out.push(Dig::Break(add(ahead, [0, -1, 0])));
        at = add(ahead, [0, -1, 0]);
        out.push(Dig::Walk(at));
    }
    out
}

/// A branch mine from `feet` along `heading`: a 1×2 tunnel `length` long, branches `branch` long to both
/// sides every `spacing` blocks (3 apart shows every ore between them: a block's faces are seen from either
/// branch), a torch every `torch_every` blocks of the main tunnel on its wall.
pub fn branch_mine(
    feet: [i32; 3],
    heading: Heading,
    length: i32,
    spacing: i32,
    branch: i32,
    torch_every: i32,
) -> Vec<Dig> {
    let mut out = Vec::new();
    let tunnel = |out: &mut Vec<Dig>, from: [i32; 3], h: Heading, n: i32| {
        let mut at = from;
        for _ in 0..n {
            let ahead = add(at, h.step());
            out.push(Dig::Break(add(ahead, [0, 1, 0])));
            out.push(Dig::Break(ahead));
            out.push(Dig::Walk(ahead));
            at = ahead;
        }
        at
    };
    let mut at = feet;
    for i in 1..=length {
        at = tunnel(&mut out, at, heading, 1);
        if torch_every > 0 && i % torch_every == 0 {
            let side = heading.sides()[0];
            let wall = add(add(at, side.step()), [0, 1, 0]);
            out.push(Dig::Torch {
                wall,
                at: add(at, [0, 1, 0]),
            });
        }
        if spacing > 0 && i % spacing == 0 {
            for side in heading.sides() {
                let end = tunnel(&mut out, at, side, branch);
                // And back to the main tunnel.
                let mut back = end;
                for _ in 0..branch {
                    back = add(back, [-side.step()[0], 0, -side.step()[2]]);
                    out.push(Dig::Walk(back));
                }
            }
        }
    }
    out
}

/// The ores worth mining, and how much each is worth a detour (blocks of walking it is worth).
pub fn ore_worth(block: &str) -> Option<f64> {
    let name = block.trim_start_matches("minecraft:");
    let name = name.strip_prefix("deepslate_").unwrap_or(name);
    Some(match name {
        "diamond_ore" => 64.0,
        "ancient_debris" => 64.0,
        "emerald_ore" => 32.0,
        "gold_ore" | "nether_gold_ore" => 16.0,
        "redstone_ore" | "lapis_ore" => 12.0,
        "iron_ore" => 16.0,
        "copper_ore" => 6.0,
        "coal_ore" => 8.0,
        _ => return None,
    })
}

/// Of the ores seen (position, block), the one most worth going to from `feet`: worth minus distance, if any
/// is worth it at all.
pub fn best_ore<'a>(
    feet: [i32; 3],
    seen: &'a [([i32; 3], String)],
) -> Option<&'a ([i32; 3], String)> {
    seen.iter()
        .filter_map(|o| {
            let worth = ore_worth(&o.1)?;
            let d =
                o.0.iter()
                    .zip(feet)
                    .map(|(a, b)| f64::from((a - b).abs()))
                    .sum::<f64>();
            (worth > d).then_some((o, worth - d))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(o, _)| o)
}

/// The best height to mine for an ore (vanilla's ore placement in 1.18+).
pub fn best_level(ore: &str) -> Option<i32> {
    Some(match ore.trim_start_matches("minecraft:") {
        "diamond" | "diamond_ore" => -58,
        "redstone" | "redstone_ore" => -58,
        "gold" | "gold_ore" => -16,
        "lapis" | "lapis_ore" => 0,
        "iron" | "iron_ore" => 16,
        "copper" | "copper_ore" => 48,
        "coal" | "coal_ore" => 96,
        "emerald" | "emerald_ore" => 232,
        "ancient_debris" | "netherite" => 15,
        _ => return None,
    })
}

/// What it knows of a cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    Air,
    Solid,
    Liquid,
    /// An ore, by block name.
    Ore(String),
}

/// What the miner knows of the world underground: the cells it has seen, and its trail.
#[derive(Default)]
pub struct Known {
    cells: std::collections::HashMap<[i32; 3], Seen>,
    trail: Vec<[i32; 3]>,
}

const FACES: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// How near it must have been to a new air cell to see its walls.
pub const SEE_NEAR: i32 = 6;

impl Known {
    pub fn get(&self, p: [i32; 3]) -> Option<&Seen> {
        self.cells.get(&p)
    }

    /// It broke `p` (or found it air) standing at `eye`: `p` is air now and its faces are seen, as the
    /// world's `name` of each says. Nothing farther than [`SEE_NEAR`] is seen.
    pub fn reveal(&mut self, p: [i32; 3], eye: [i32; 3], name: &dyn Fn([i32; 3]) -> String) {
        self.cells.insert(p, Seen::Air);
        let near = (0..3).all(|k| (p[k] - eye[k]).abs() <= SEE_NEAR);
        if !near {
            return;
        }
        for f in FACES {
            let q = add(p, f);
            if matches!(self.cells.get(&q), Some(Seen::Air)) {
                continue;
            }
            let block = name(q);
            let seen = if ore_worth(&block).is_some() {
                Seen::Ore(block)
            } else if block.ends_with("lava") || block.ends_with("water") {
                Seen::Liquid
            } else if block.ends_with("air") {
                Seen::Air
            } else {
                Seen::Solid
            };
            self.cells.insert(q, seen);
        }
    }

    /// It stood at `feet`: a crumb of its way back.
    pub fn walked(&mut self, feet: [i32; 3]) {
        if self.trail.last() != Some(&feet) {
            self.trail.push(feet);
        }
    }

    /// Its way back to where it came in: its trail backward, short cuts taken where a later crumb touches an
    /// earlier one (a loop in its tunnel).
    pub fn way_back(&self) -> Vec<[i32; 3]> {
        let mut out: Vec<[i32; 3]> = Vec::new();
        for &p in self.trail.iter().rev() {
            if let Some(i) = out.iter().position(|q| *q == p) {
                out.truncate(i + 1);
            } else {
                out.push(p);
            }
        }
        out
    }

    /// The ores it knows of, by position.
    pub fn ores(&self) -> Vec<([i32; 3], String)> {
        let mut out: Vec<_> = self
            .cells
            .iter()
            .filter_map(|(p, s)| {
                if let Seen::Ore(name) = s {
                    Some((*p, name.clone()))
                } else {
                    None
                }
            })
            .collect();
        out.sort();
        out
    }

    /// The vein of the ore at `p`: it and the ores of the same kind it knows touching it, nearest first.
    pub fn vein(&self, p: [i32; 3]) -> Vec<[i32; 3]> {
        let Some(Seen::Ore(kind)) = self.cells.get(&p) else {
            return Vec::new();
        };
        let kind = kind
            .trim_start_matches("minecraft:")
            .trim_start_matches("deepslate_")
            .to_owned();
        let same = |q: &[i32; 3]| matches!(self.cells.get(q), Some(Seen::Ore(k)) if k.trim_start_matches("minecraft:").trim_start_matches("deepslate_") == kind);
        let mut out = vec![p];
        let mut i = 0;
        while i < out.len() {
            for f in FACES {
                let q = add(out[i], f);
                if same(&q) && !out.contains(&q) {
                    out.push(q);
                }
            }
            i += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stone(_p: [i32; 3]) -> Cell {
        Cell::Solid
    }

    #[test]
    fn lava_behind_and_gravel_above_are_dangers() {
        let lava_behind = |p: [i32; 3]| {
            if p == [2, 0, 0] {
                Cell::Lava
            } else {
                Cell::Solid
            }
        };
        assert_eq!(
            danger(&lava_behind, [1, 0, 0], [0, 0, 0]),
            Some(Danger::Liquid([2, 0, 0], Cell::Lava))
        );
        let gravel = |p: [i32; 3]| {
            if p == [1, 1, 0] {
                Cell::Falling
            } else {
                Cell::Solid
            }
        };
        assert_eq!(
            danger(&gravel, [1, 0, 0], [0, 0, 0]),
            Some(Danger::Falls([1, 1, 0]))
        );
        assert_eq!(danger(&stone, [1, 0, 0], [0, 0, 0]), None);
        // Water where it stands is its own side: no danger from there.
        let water_here = |p: [i32; 3]| {
            if p == [0, 0, 0] {
                Cell::Water
            } else {
                Cell::Solid
            }
        };
        assert_eq!(danger(&water_here, [1, 0, 0], [0, 0, 0]), None);
        let bedrock = |_p: [i32; 3]| Cell::Unbreakable;
        assert_eq!(
            danger(&bedrock, [1, 0, 0], [0, 0, 0]),
            Some(Danger::Unbreakable)
        );
    }

    #[test]
    fn a_staircase_steps_down_one_a_block_to_the_level() {
        let plan = staircase([0, 64, 0], Heading::East, 60);
        let walks: Vec<_> = plan
            .iter()
            .filter_map(|d| if let Dig::Walk(p) = d { Some(*p) } else { None })
            .collect();
        assert_eq!(walks, [[1, 63, 0], [2, 62, 0], [3, 61, 0], [4, 60, 0]]);
        // Every walk's feet and head are dug first.
        for (i, d) in plan.iter().enumerate() {
            if let Dig::Walk(p) = d {
                let dug: Vec<_> = plan[..i]
                    .iter()
                    .filter_map(|d| {
                        if let Dig::Break(b) = d {
                            Some(*b)
                        } else {
                            None
                        }
                    })
                    .collect();
                assert!(
                    dug.contains(p) && dug.contains(&add(*p, [0, 1, 0])),
                    "{p:?}"
                );
            }
        }
    }

    #[test]
    fn a_branch_mine_has_branches_and_torches_on_the_wall() {
        let plan = branch_mine([0, -58, 0], Heading::North, 9, 3, 4, 8);
        let torches = plan
            .iter()
            .filter(|d| matches!(d, Dig::Torch { .. }))
            .count();
        assert_eq!(torches, 1);
        let Some(Dig::Torch { wall, at }) = plan.iter().find(|d| matches!(d, Dig::Torch { .. }))
        else {
            unreachable!()
        };
        assert_eq!(*at, [0, -57, -8]);
        assert_eq!(*wall, [-1, -57, -8], "on the west wall");
        // Branches at 3, 6, 9 reach four blocks to each side.
        let broken: Vec<_> = plan
            .iter()
            .filter_map(|d| {
                if let Dig::Break(b) = d {
                    Some(*b)
                } else {
                    None
                }
            })
            .collect();
        for z in [-3, -6, -9] {
            assert!(
                broken.contains(&[4, -58, z]) && broken.contains(&[-4, -58, z]),
                "branch at {z}"
            );
        }
        assert!(!broken.contains(&[4, -58, -4]), "no branch between");
        // It ends back in the main tunnel.
        let Some(Dig::Walk(last)) = plan.iter().rev().find(|d| matches!(d, Dig::Walk(_))) else {
            unreachable!()
        };
        assert_eq!(*last, [0, -58, -9]);
    }

    #[test]
    fn it_knows_only_what_its_tunnel_exposed() {
        // Iron at [2, 0, 1] beside the tunnel, diamond deep in the stone at [2, 0, 5].
        let world = |p: [i32; 3]| match p {
            [2, 0, 1] | [3, 0, 1] => "minecraft:iron_ore".to_owned(),
            [2, 0, 5] => "minecraft:diamond_ore".to_owned(),
            _ => "minecraft:stone".to_owned(),
        };
        let mut known = Known::default();
        for x in 0..4 {
            known.reveal([x, 0, 0], [x, 1, 0], &world);
            known.walked([x, 0, 0]);
        }
        assert_eq!(
            known.ores(),
            [
                ([2, 0, 1], "minecraft:iron_ore".to_owned()),
                ([3, 0, 1], "minecraft:iron_ore".to_owned())
            ]
        );
        assert_eq!(known.get([2, 0, 5]), None, "no x-ray");
        assert_eq!(known.vein([2, 0, 1]), [[2, 0, 1], [3, 0, 1]]);
        // Far from where it stands, a broken block shows nothing round it.
        known.reveal([40, 0, 0], [0, 1, 0], &world);
        assert_eq!(known.get([41, 0, 0]), None);
        assert_eq!(
            known.way_back(),
            [[3, 0, 0], [2, 0, 0], [1, 0, 0], [0, 0, 0]]
        );
    }

    #[test]
    fn the_way_back_cuts_its_loops() {
        let mut known = Known::default();
        for p in [
            [0, 0, 0],
            [1, 0, 0],
            [1, 0, 1],
            [0, 0, 1],
            [0, 0, 0],
            [0, 0, -1],
        ] {
            known.walked(p);
        }
        assert_eq!(known.way_back(), [[0, 0, -1], [0, 0, 0]]);
    }

    #[test]
    fn it_goes_for_the_ore_worth_the_walk() {
        let seen = vec![
            ([3, 0, 0], "minecraft:coal_ore".to_owned()),
            ([20, 0, 0], "minecraft:deepslate_diamond_ore".to_owned()),
            ([40, 0, 0], "minecraft:copper_ore".to_owned()),
            ([1, 0, 0], "minecraft:stone".to_owned()),
        ];
        assert_eq!(
            best_ore([0, 0, 0], &seen).unwrap().1,
            "minecraft:deepslate_diamond_ore"
        );
        assert_eq!(
            best_ore([0, 0, 0], &seen[2..]),
            None,
            "copper 40 away isn't worth it"
        );
        assert_eq!(best_level("diamond"), Some(-58));
        assert_eq!(best_level("dirt"), None);
    }
}
