//! A test mod's feature and placement modifier types, through the feature graph.
use super::*;
use crate::worldgen::{
    anchor::WorldGenerationContext,
    feature::FeatureBlocks,
    feature_catalog::FeatureCatalog,
    feature_graph::{FeatureExecutionError, PlacedFeatureDefinition},
    tags::TagDefinitions,
};
use horizon_core::random::LegacyRandom;
use std::collections::HashMap;

/// A world of loose blocks that records every write in order.
#[derive(Default)]
struct Blocks {
    blocks: HashMap<[i32; 3], BlockStateId>,
    writes: Vec<[i32; 3]>,
}
impl FeatureWorld for Blocks {
    type Error = PlacementQueryError;
    fn block(&mut self, position: [i32; 3]) -> Result<BlockStateId, Self::Error> {
        Ok(self
            .blocks
            .get(&position)
            .copied()
            .unwrap_or(BlockStateId(0)))
    }
    fn set_block(
        &mut self,
        position: [i32; 3],
        state: BlockStateId,
        _flags: i32,
    ) -> Result<bool, Self::Error> {
        if !(-64..320).contains(&position[1]) {
            return Ok(false);
        }
        self.blocks.insert(position, state);
        self.writes.push(position);
        Ok(true)
    }
}
impl PlacementContext for Blocks {
    fn generation(&self) -> WorldGenerationContext {
        WorldGenerationContext::new(-64, 384, 63)
    }
    fn min_y(&mut self) -> Result<i32, PlacementQueryError> {
        Ok(-64)
    }
    fn max_y(&mut self) -> Result<i32, PlacementQueryError> {
        Ok(319)
    }
    fn height(&mut self, _: HeightmapType, _: i32, _: i32) -> Result<i32, PlacementQueryError> {
        Ok(64)
    }
}
use crate::worldgen::feature::FeatureWorld;

fn config(json: &str) -> serde_json::Value {
    serde_json::from_str(json).unwrap()
}

/// `test:pillar`: `height` blocks of state `state` up from the origin, one `nextInt(4)` draw.
struct PillarType;
struct Pillar {
    height: i32,
    state: u32,
}
impl ModFeatureType for PillarType {
    fn owner(&self) -> &str {
        "test"
    }
    fn decode(&self, json: &str) -> Result<ModFeatureDecoded, String> {
        let value = config(json);
        Ok(ModFeatureDecoded {
            feature: Arc::new(Pillar {
                height: value["height"].as_i64().ok_or("height")? as i32,
                state: value["state"].as_u64().ok_or("state")? as u32,
            }),
            needs: ModNeeds::default(),
        })
    }
}
impl ModFeature for Pillar {
    fn place(&self, target: &mut dyn ModWorldgenTarget, origin: [i32; 3]) -> Result<bool, String> {
        target.next_int(4).ok_or("bound")?;
        let mut any = false;
        for dy in 0..self.height {
            any |= target.set_block(
                [origin[0], origin[1] + dy, origin[2]],
                BlockStateId(self.state),
                2,
            );
        }
        Ok(any)
    }
}

/// `test:composite`: places each of its `features` at the origin.
struct CompositeType;
struct Composite(usize);
impl ModFeatureType for CompositeType {
    fn owner(&self) -> &str {
        "test"
    }
    fn decode(&self, json: &str) -> Result<ModFeatureDecoded, String> {
        let value = config(json);
        let features: Vec<String> = value["features"]
            .as_array()
            .ok_or("features")?
            .iter()
            .map(|feature| feature.to_string())
            .collect();
        Ok(ModFeatureDecoded {
            feature: Arc::new(Composite(features.len())),
            needs: ModNeeds {
                placed_features: features,
                biome_sets: vec![],
            },
        })
    }
}
impl ModFeature for Composite {
    fn place(&self, target: &mut dyn ModWorldgenTarget, origin: [i32; 3]) -> Result<bool, String> {
        let mut any = false;
        for index in 0..self.0 {
            any |= target.place_feature(index, origin)?;
        }
        Ok(any)
    }
}

/// `test:fail`: always an error.
struct FailType;
struct Fail;
impl ModFeatureType for FailType {
    fn owner(&self) -> &str {
        "test"
    }
    fn decode(&self, _: &str) -> Result<ModFeatureDecoded, String> {
        Ok(ModFeatureDecoded {
            feature: Arc::new(Fail),
            needs: ModNeeds::default(),
        })
    }
}
impl ModFeature for Fail {
    fn place(&self, _: &mut dyn ModWorldgenTarget, _: [i32; 3]) -> Result<bool, String> {
        Err("broken".into())
    }
}

/// `test:twice_east`: the position, the one east of it, then the position again.
struct TwiceEastType;
struct TwiceEast;
impl ModPlacementType for TwiceEastType {
    fn owner(&self) -> &str {
        "test"
    }
    fn decode(&self, _: &str) -> Result<ModPlacementDecoded, String> {
        Ok(ModPlacementDecoded {
            modifier: Arc::new(TwiceEast),
            needs: ModNeeds::default(),
        })
    }
}
impl ModPlacement for TwiceEast {
    fn modify(
        &self,
        target: &mut dyn ModWorldgenTarget,
        [x, y, z]: [i32; 3],
    ) -> Result<Vec<[i32; 3]>, String> {
        // One draw from the caller's random, between the chain's own.
        target.next_long();
        Ok(vec![[x, y, z], [x + 1, y, z], [x, y, z]])
    }
}

fn install() {
    let _ = install_mod_feature_types(ModFeatureTypes::from([
        (
            "test:pillar".to_owned(),
            Arc::new(PillarType) as Arc<dyn ModFeatureType>,
        ),
        ("test:composite".to_owned(), Arc::new(CompositeType) as _),
        ("test:fail".to_owned(), Arc::new(FailType) as _),
    ]));
    let _ = install_mod_placement_types(ModPlacementTypes::from([(
        "test:twice_east".to_owned(),
        Arc::new(TwiceEastType) as Arc<dyn ModPlacementType>,
    )]));
}

fn blocks() -> FeatureBlocks {
    let id = BlockStateId(0);
    FeatureBlocks {
        air: id,
        stone: id,
        cobblestone: id,
        end_stone: id,
        obsidian: id,
    }
}

fn place(json: &str, world: &mut Blocks, random: &mut LegacyRandom) -> bool {
    PlacedFeatureDefinition::from_json(json)
        .unwrap()
        .place(world, random, [0, 64, 0], blocks())
        .unwrap()
}

#[test]
fn a_mod_feature_places_from_a_placed_feature() {
    install();
    let mut world = Blocks::default();
    let placed = place(
        r#"{"feature": {"type": "test:pillar", "height": 3, "state": 7}, "placement": []}"#,
        &mut world,
        &mut LegacyRandom::new(0),
    );
    assert!(placed);
    assert_eq!(world.writes, [[0, 64, 0], [0, 65, 0], [0, 66, 0]]);
    assert_eq!(world.blocks[&[0, 66, 0]], BlockStateId(7));
}

#[test]
fn a_mod_feature_draws_from_the_callers_random() {
    install();
    let mut random = LegacyRandom::new(42);
    place(
        r#"{"feature": {"type": "test:pillar", "height": 1, "state": 1}, "placement": []}"#,
        &mut Blocks::default(),
        &mut random,
    );
    let mut expected = LegacyRandom::new(42);
    expected.next_int_bound(4).unwrap();
    assert_eq!(random.next_long(), expected.next_long());
}

#[test]
fn a_mod_placement_modifier_emits_in_order_with_duplicates() {
    install();
    let mut world = Blocks::default();
    let mut random = LegacyRandom::new(5);
    place(
        r#"{"feature": {"type": "test:pillar", "height": 1, "state": 2},
            "placement": [{"type": "test:twice_east"}]}"#,
        &mut world,
        &mut random,
    );
    assert_eq!(world.writes, [[0, 64, 0], [1, 64, 0], [0, 64, 0]]);
    // The modifier's one nextLong, then each feature call's nextInt(4), all on one stream.
    let mut expected = LegacyRandom::new(5);
    expected.next_long();
    for _ in 0..3 {
        expected.next_int_bound(4).unwrap();
    }
    assert_eq!(random.next_long(), expected.next_long());
}

#[test]
fn a_mod_feature_places_its_placed_features() {
    install();
    let mut world = Blocks::default();
    let placed = place(
        r#"{"feature": {"type": "test:composite", "features": [
            {"feature": {"type": "test:pillar", "height": 1, "state": 3}, "placement": []},
            {"feature": {"type": "test:pillar", "height": 1, "state": 4},
             "placement": [{"type": "minecraft:offset", "x": 0, "y": 5, "z": 0}]}
        ]}, "placement": []}"#,
        &mut world,
        &mut LegacyRandom::new(1),
    );
    assert!(placed);
    assert_eq!(world.writes, [[0, 64, 0], [0, 69, 0]]);
    assert_eq!(world.blocks[&[0, 69, 0]], BlockStateId(4));
}

#[test]
fn the_catalog_expands_a_mod_features_named_children() {
    install();
    let placed = BTreeMap::from([(
        "test:one_block".to_owned(),
        r#"{"feature": {"type": "test:pillar", "height": 1, "state": 9}, "placement": []}"#
            .to_owned(),
    )]);
    let catalog =
        FeatureCatalog::from_resources(&BTreeMap::new(), &placed, &TagDefinitions::default())
            .unwrap();
    let definition = catalog
        .placed_feature(
            r#"{"feature": {"type": "test:composite", "features": ["test:one_block"]},
                "placement": []}"#,
        )
        .unwrap();
    let mut world = Blocks::default();
    assert!(
        definition
            .place(&mut world, &mut LegacyRandom::new(0), [0, 64, 0], blocks())
            .unwrap()
    );
    assert_eq!(world.blocks[&[0, 64, 0]], BlockStateId(9));
}

#[test]
fn a_mod_features_error_ends_the_run_naming_the_type() {
    install();
    let error = PlacedFeatureDefinition::from_json(
        r#"{"feature": {"type": "test:fail"}, "placement": []}"#,
    )
    .unwrap()
    .place(
        &mut Blocks::default(),
        &mut LegacyRandom::new(0),
        [0, 64, 0],
        blocks(),
    )
    .unwrap_err();
    assert!(
        matches!(&error, FeatureExecutionError::Mod(message) if message == "test:fail: broken"),
        "{error}"
    );
}

#[test]
fn a_type_no_mod_registered_is_still_refused() {
    install();
    assert!(
        PlacedFeatureDefinition::from_json(
            r#"{"feature": {"type": "test:unknown"}, "placement": []}"#
        )
        .is_err()
    );
    assert!(
        PlacedFeatureDefinition::from_json(
            r#"{"feature": {"type": "minecraft:no_op"}, "placement": [{"type": "test:unknown"}]}"#
        )
        .is_err()
    );
}
