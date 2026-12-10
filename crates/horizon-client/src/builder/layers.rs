//! A build the AI player makes with its own hands, layer by layer: the order it places a plan's blocks in,
//! the direction its choice (up, down from a ceiling, or toward a side), and the bill of materials, for the
//! whole build and each layer. Within a layer a block comes after one it touches, so every block placed
//! leans on the world or on one placed before it (a player can't place a block on nothing); a plan that
//! can't be built so in that direction says where it can't.

use std::collections::{BTreeMap, HashSet, VecDeque};

/// Which way the layers go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Bottom layer first.
    Up,
    /// Top layer first, hanging from what is above (a cave's ceiling).
    Down,
    /// From the north (-Z) side to the south, and so on.
    South,
    North,
    East,
    West,
}

impl Direction {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "up" => Self::Up,
            "down" => Self::Down,
            "south" => Self::South,
            "north" => Self::North,
            "east" => Self::East,
            "west" => Self::West,
            _ => return None,
        })
    }

    /// The layer a position is in, in the order they are built.
    fn layer(self, p: [i32; 3]) -> i32 {
        match self {
            Self::Up => p[1],
            Self::Down => -p[1],
            Self::South => p[2],
            Self::North => -p[2],
            Self::East => p[0],
            Self::West => -p[0],
        }
    }
}

/// One layer: its blocks in the order they go, and what it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub blocks: Vec<([i32; 3], String)>,
    pub materials: BTreeMap<String, usize>,
}

/// The layers of a plan, and the whole bill.
#[derive(Clone, Debug, PartialEq)]
pub struct Layered {
    pub layers: Vec<Layer>,
    pub materials: BTreeMap<String, usize>,
}

/// The item a placed block takes: its name without states; air takes nothing (it is dug, not placed).
fn material(block: &str) -> Option<String> {
    let name = block.split('[').next().unwrap_or(block).trim();
    let name = if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    };
    (!matches!(
        name.as_str(),
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    ))
    .then_some(name)
}

const NEIGHBOURS: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// `blocks` in layers along `direction`, each layer's blocks in an order where each touches one already
/// there (`solid(x, y, z)`: the world's blocks a block may lean on) or placed before it. Err with the
/// first block that has nothing to lean on, in its layer's order.
pub fn layered(
    blocks: &[([i32; 3], String)],
    direction: Direction,
    solid: &dyn Fn(i32, i32, i32) -> bool,
) -> Result<Layered, String> {
    let mut by_layer: BTreeMap<i32, Vec<&([i32; 3], String)>> = BTreeMap::new();
    for b in blocks {
        by_layer.entry(direction.layer(b.0)).or_default().push(b);
    }
    let mut placed: HashSet<[i32; 3]> = HashSet::new();
    let mut out = Layered {
        layers: Vec::new(),
        materials: BTreeMap::new(),
    };
    for (_, layer) in by_layer {
        let held = |p: [i32; 3], placed: &HashSet<[i32; 3]>| {
            NEIGHBOURS.iter().any(|d| {
                let q = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                placed.contains(&q) || solid(q[0], q[1], q[2])
            })
        };
        // From what holds outward: a walk over the layer's blocks from those held now.
        let in_layer: HashSet<[i32; 3]> = layer.iter().map(|b| b.0).collect();
        let names: std::collections::HashMap<[i32; 3], &str> =
            layer.iter().map(|b| (b.0, b.1.as_str())).collect();
        let mut queue: VecDeque<[i32; 3]> = layer
            .iter()
            .map(|b| b.0)
            .filter(|p| held(*p, &placed))
            .collect();
        let mut done: HashSet<[i32; 3]> = HashSet::new();
        let mut ordered = Vec::new();
        while let Some(p) = queue.pop_front() {
            if !done.insert(p) {
                continue;
            }
            placed.insert(p);
            ordered.push((p, names[&p].to_owned()));
            for d in NEIGHBOURS {
                let q = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                if in_layer.contains(&q) && !done.contains(&q) {
                    queue.push_back(q);
                }
            }
        }
        if ordered.len() < layer.len() {
            let stuck = layer
                .iter()
                .find(|b| !done.contains(&b.0))
                .expect("one is left");
            return Err(format!(
                "{} at {:?} has nothing to lean on building {direction:?}: build another way, or start from a block it can",
                stuck.1, stuck.0
            ));
        }
        let mut materials = BTreeMap::new();
        for (_, block) in &ordered {
            if let Some(m) = material(block) {
                *materials.entry(m.clone()).or_insert(0) += 1;
                *out.materials.entry(m).or_insert(0) += 1;
            }
        }
        out.layers.push(Layer {
            blocks: ordered,
            materials,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tower() -> Vec<([i32; 3], String)> {
        // A 3x3 hollow tower of stone, 4 high, a glass top.
        let mut out = Vec::new();
        for y in 64..68 {
            for x in 0..3 {
                for z in 0..3 {
                    if y == 67 {
                        out.push(([x, y, z], "minecraft:glass".to_owned()));
                    } else if x != 1 || z != 1 {
                        out.push(([x, y, z], "stone".to_owned()));
                    }
                }
            }
        }
        out
    }

    fn ground(_x: i32, y: i32, _z: i32) -> bool {
        y < 64
    }

    #[test]
    fn up_from_the_ground_with_its_bill() {
        let built = layered(&tower(), Direction::Up, &ground).unwrap();
        assert_eq!(built.layers.len(), 4);
        assert_eq!(
            built.layers[0].materials,
            BTreeMap::from([("minecraft:stone".to_owned(), 8)])
        );
        assert_eq!(
            built.layers[3].materials,
            BTreeMap::from([("minecraft:glass".to_owned(), 9)])
        );
        assert_eq!(built.materials["minecraft:stone"], 24);
        assert_eq!(built.materials["minecraft:glass"], 9);
        assert!(
            built
                .layers
                .iter()
                .all(|l| l.blocks.iter().all(|b| b.0[1] == l.blocks[0].0[1]))
        );
    }

    #[test]
    fn down_only_from_a_ceiling() {
        // In the open, top first has nothing to lean on.
        assert!(layered(&tower(), Direction::Down, &ground).is_err());
        // Under a ceiling at y 68 it hangs from it.
        let cave = |x: i32, y: i32, z: i32| ground(x, y, z) || y >= 68;
        let built = layered(&tower(), Direction::Down, &cave).unwrap();
        assert_eq!(built.layers[0].blocks[0].0[1], 67, "the top first");
    }

    #[test]
    fn sideways_each_block_leans_on_one_before_it() {
        // A wall along X, built from the west end east: every block after the first touches one placed.
        let wall: Vec<_> = (0..6)
            .flat_map(|x| (64..67).map(move |y| ([x, y, 0], "oak_planks".to_owned())))
            .collect();
        let built = layered(&wall, Direction::East, &ground).unwrap();
        assert_eq!(built.layers.len(), 6);
        let mut placed = HashSet::new();
        for layer in &built.layers {
            for (p, _) in &layer.blocks {
                let leans = ground(p[0], p[1] - 1, p[2])
                    || NEIGHBOURS
                        .iter()
                        .any(|d| placed.contains(&[p[0] + d[0], p[1] + d[1], p[2] + d[2]]));
                assert!(leans, "{p:?}");
                placed.insert(*p);
            }
        }
        // A floating block can't be built anyhow.
        let floating = [([0, 80, 0], "stone".to_owned())];
        assert!(layered(&floating, Direction::Up, &ground).is_err());
        // Air is dug, not bought.
        let dig = [([0, 63, 0], "minecraft:air".to_owned())];
        assert!(
            layered(&dig, Direction::Up, &ground)
                .unwrap()
                .materials
                .is_empty()
        );
    }
}
