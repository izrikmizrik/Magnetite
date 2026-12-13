//! A test mod's trunk, foliage and root placers and decorator, in trees decoded and placed
//! through the vanilla worldgen data. Needs the prepared client resources (skipped when absent).
use crate::registry::{BlockRegistry, BlockStateId};
use crate::worldgen::{
    anchor::WorldGenerationContext,
    feature::FeatureWorld,
    generator::GeneratorData,
    live::LiveFeatures,
    mod_features::{
        ModFoliageAttachment, ModFoliagePlacer, ModRootPlacer, ModTreeDecorator, ModTreeNeeds,
        ModTreePart, ModTreePartKind, ModTreePartType, ModTreePartTypes, ModTreeTarget,
        ModTrunkPlacer, install_mod_tree_part_types,
    },
    placement::{PlacementContext, PlacementQueryError},
};
use horizon_core::random::LegacyRandom;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

fn features() -> Option<&'static LiveFeatures> {
    static FEATURES: OnceLock<Option<LiveFeatures>> = OnceLock::new();
    FEATURES
        .get_or_init(|| {
            let root = std::env::var_os("HORIZON_RESOURCES")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../.local/horizon-client")
                        .join(horizon_core::VANILLA_VERSION)
                });
            if !root.join("worldgen/blocks/block-properties.nbt").exists() {
                eprintln!(
                    "skipping mod tree part tests: no resources at {}",
                    root.display()
                );
                return None;
            }
            install();
            let registry: &'static BlockRegistry = Box::leak(Box::new(
                crate::level::data::load_registry(&root).expect("registry"),
            ));
            let data = GeneratorData::load(&root.join("worldgen"), registry).expect("data");
            LiveFeatures::new(&data).expect("features")
        })
        .as_ref()
}

/// A column of `free_tree_height` logs along Y, then foliage at its top.
struct Column;
impl ModTrunkPlacer for Column {
    fn place_trunk(
        &self,
        target: &mut dyn ModTreeTarget,
        free_tree_height: i32,
        [x, y, z]: [i32; 3],
    ) -> Result<Vec<ModFoliageAttachment>, String> {
        target.place_below_trunk([x, y - 1, z]);
        for dy in 0..free_tree_height {
            target.place_log([x, y + dy, z], Some('y'));
        }
        Ok(vec![ModFoliageAttachment {
            pos: [x, y + free_tree_height, z],
            radius_offset: 0,
            double_trunk: false,
        }])
    }
}
/// Its foliage height is its int provider's; it places one leaf per height step, `offset`
/// above the attachment.
struct Cap;
impl ModFoliagePlacer for Cap {
    fn foliage_height(&self, target: &mut dyn ModTreeTarget, _: i32) -> Result<i32, String> {
        target.sample_int(0).ok_or_else(|| "no height".to_owned())
    }
    fn foliage_radius(
        &self,
        _: &mut dyn ModTreeTarget,
        _: i32,
        radius: i32,
    ) -> Result<i32, String> {
        Ok(radius)
    }
    fn create_foliage(
        &self,
        target: &mut dyn ModTreeTarget,
        _: i32,
        attachment: ModFoliageAttachment,
        foliage_height: i32,
        _: i32,
        offset: i32,
    ) -> Result<(), String> {
        let [x, y, z] = attachment.pos;
        for dy in 0..foliage_height {
            target.place_leaf([x, y + offset - dy, z]);
        }
        Ok(())
    }
}
/// Its state provider's block west of the lowest log.
struct Marker;
impl ModTreeDecorator for Marker {
    fn place(&self, target: &mut dyn ModTreeTarget) -> Result<(), String> {
        let [x, y, z] = target.logs()[0];
        let at = [x - 1, y, z];
        let state = target.sample_state(0, at).ok_or("no state")?;
        target.set_decoration(at, state);
        Ok(())
    }
}
/// One root under the trunk origin, then a refusal when the origin is not free.
struct Stilt;
impl ModRootPlacer for Stilt {
    fn place_roots(
        &self,
        target: &mut dyn ModTreeTarget,
        origin: [i32; 3],
        _: [i32; 3],
    ) -> Result<bool, String> {
        if !target.can_place_root(origin) {
            return Ok(false);
        }
        target.place_root(origin);
        Ok(true)
    }
}

struct Type(fn() -> (ModTreePart, ModTreeNeeds));
impl ModTreePartType for Type {
    fn owner(&self) -> &str {
        "test"
    }
    fn decode(&self, _: &str) -> Result<(ModTreePart, ModTreeNeeds), String> {
        Ok((self.0)())
    }
}

fn install() {
    let ty = |kind, id: &str, f| ((kind, id.to_owned()), Arc::new(Type(f)) as _);
    let _ = install_mod_tree_part_types(ModTreePartTypes::from([
        ty(ModTreePartKind::Trunk, "test:column", || {
            (
                ModTreePart::Trunk(Arc::new(Column)),
                ModTreeNeeds::default(),
            )
        }),
        ty(ModTreePartKind::Foliage, "test:cap", || {
            let needs = ModTreeNeeds {
                int_providers: vec!["2".into()],
                ..ModTreeNeeds::default()
            };
            (ModTreePart::Foliage(Arc::new(Cap)), needs)
        }),
        ty(ModTreePartKind::Decorator, "test:marker", || {
            let needs = ModTreeNeeds {
                state_providers: vec![r#"{"id": "minecraft:stone"}"#.into()],
                ..ModTreeNeeds::default()
            };
            (ModTreePart::Decorator(Arc::new(Marker)), needs)
        }),
        ty(ModTreePartKind::Trunk, "test:burrow", || {
            let needs = ModTreeNeeds {
                can_grow_through: Some(r#"["minecraft:stone"]"#.into()),
                ..ModTreeNeeds::default()
            };
            (ModTreePart::Trunk(Arc::new(Column)), needs)
        }),
        ty(ModTreePartKind::Foliage, "test:rooted_cap", || {
            let needs = ModTreeNeeds {
                int_providers: vec!["2".into()],
                can_grow_through: Some(r#"["minecraft:stone"]"#.into()),
                ..ModTreeNeeds::default()
            };
            (ModTreePart::Foliage(Arc::new(Cap)), needs)
        }),
        ty(ModTreePartKind::Root, "test:stilt", || {
            (ModTreePart::Root(Arc::new(Stilt)), ModTreeNeeds::default())
        }),
    ]));
}

/// Grass below y 64, air above.
struct World {
    registry: &'static BlockRegistry,
    blocks: HashMap<[i32; 3], BlockStateId>,
}
impl World {
    fn new(features: &'static LiveFeatures) -> Self {
        Self {
            registry: features.registry(),
            blocks: HashMap::new(),
        }
    }
    fn name(&mut self, p: [i32; 3]) -> &str {
        let state = self.block(p).unwrap();
        &self.registry.state(state).unwrap().name
    }
}
impl FeatureWorld for World {
    type Error = PlacementQueryError;
    fn block(&mut self, p: [i32; 3]) -> Result<BlockStateId, Self::Error> {
        Ok(self.blocks.get(&p).copied().unwrap_or_else(|| {
            let name = if p[1] < 64 {
                "minecraft:grass_block"
            } else {
                "minecraft:air"
            };
            self.registry.default_state(name).unwrap()
        }))
    }
    fn set_block(&mut self, p: [i32; 3], state: BlockStateId, _: i32) -> Result<bool, Self::Error> {
        self.blocks.insert(p, state);
        Ok(true)
    }
}
impl PlacementContext for World {
    fn generation(&self) -> WorldGenerationContext {
        WorldGenerationContext::new(-64, 384, 63)
    }
    fn min_y(&mut self) -> Result<i32, PlacementQueryError> {
        Ok(-64)
    }
    fn max_y(&mut self) -> Result<i32, PlacementQueryError> {
        Ok(319)
    }
    fn height(
        &mut self,
        _: crate::heightmap::HeightmapType,
        _: i32,
        _: i32,
    ) -> Result<i32, PlacementQueryError> {
        Ok(64)
    }
}

fn tree(trunk: &str, foliage: &str, roots: &str, decorators: &str) -> String {
    format!(
        r#"{{"type": "minecraft:tree",
            "trunk_provider": {{"id": "minecraft:oak_log", "properties": {{"axis": "y"}}}},
            "foliage_provider": {{"id": "minecraft:oak_leaves", "properties": {{"distance": "7", "persistent": "false", "waterlogged": "false"}}}},
            "below_trunk_provider": {{"type": "minecraft:simple", "state": {{"id": "minecraft:dirt"}}}},
            "trunk_placer": {trunk},
            "foliage_placer": {foliage},
            {roots}
            "minimum_size": {{"type": "minecraft:two_layers_feature_size"}},
            "decorators": [{decorators}]
        }}"#
    )
}

/// A tree of a mod's trunk, foliage and decorator grows where the parts put it: the column, the
/// foliage height from the placer's int provider, the decoration from its state provider.
#[test]
fn a_tree_of_mod_parts_grows() {
    let Some(features) = features() else { return };
    let json = tree(
        r#"{"type": "test:column", "base_height": 3, "height_rand_a": 0, "height_rand_b": 0}"#,
        r#"{"type": "test:cap", "radius": 0, "offset": 0}"#,
        "",
        r#"{"type": "test:marker"}"#,
    );
    let feature = features.decode_inline(&json).expect("decodes");
    let mut world = World::new(features);
    let mut random = LegacyRandom::new(1);
    assert!(features.place_definition(&feature, "tree", &mut world, &mut random, [0, 64, 0]));
    assert_eq!(world.name([0, 63, 0]), "minecraft:dirt");
    // The column places all 3 logs of the free height; of the 2 leaves from its top down, the
    // one on the top log is refused as tryPlaceLeaf refuses it.
    for y in 64..67 {
        assert_eq!(world.name([0, y, 0]), "minecraft:oak_log", "y {y}");
    }
    assert_eq!(world.name([0, 67, 0]), "minecraft:oak_leaves");
    // The block below the trunk goes through the trunk setter, as vanilla's does, so it is the
    // lowest of the logs the decorator reads.
    assert_eq!(world.name([-1, 63, 0]), "minecraft:stone");
}

/// A mod's root placer places through the tree's root provider, and its refusal places no tree.
#[test]
fn a_mod_root_placer_places_roots_or_refuses() {
    let Some(features) = features() else { return };
    let json = tree(
        r#"{"type": "minecraft:straight_trunk_placer", "base_height": 2, "height_rand_a": 0, "height_rand_b": 0}"#,
        r#"{"type": "minecraft:blob_foliage_placer", "radius": 0, "offset": 0, "height": 1}"#,
        r#""root_placer": {"type": "test:stilt", "trunk_offset_y": 2, "root_provider": {"id": "minecraft:mangrove_roots", "properties": {"waterlogged": "false"}}},"#,
        "",
    );
    let feature = features.decode_inline(&json).expect("decodes");
    let mut world = World::new(features);
    let mut random = LegacyRandom::new(1);
    assert!(features.place_definition(&feature, "tree", &mut world, &mut random, [0, 64, 0]));
    // The root at the origin; the trunk two above it, the soil block between.
    assert_eq!(world.name([0, 64, 0]), "minecraft:mangrove_roots");
    assert_eq!(world.name([0, 65, 0]), "minecraft:dirt");
    assert_eq!(world.name([0, 66, 0]), "minecraft:oak_log");

    let mut world = World::new(features);
    let stone = world.registry.default_state("minecraft:stone").unwrap();
    world.blocks.insert([0, 64, 0], stone);
    assert!(!features.place_definition(&feature, "tree", &mut world, &mut random, [0, 64, 0]));
    assert_eq!(world.name([0, 66, 0]), "minecraft:air");
}

/// A type registered in one part registry is not another's.
#[test]
fn a_mod_part_type_is_only_its_registrys() {
    let Some(features) = features() else { return };
    let json = tree(
        r#"{"type": "test:cap", "base_height": 3, "height_rand_a": 0, "height_rand_b": 0}"#,
        r#"{"type": "test:cap", "radius": 0, "offset": 0}"#,
        "",
        "",
    );
    assert!(features.decode_inline(&json).is_err());
}

/// A mod trunk's `can_grow_through` blocks are valid tree positions for it, as an upwards
/// branching trunk's are: its log replaces them, where a plain mod trunk's cannot. Only a trunk
/// may name them.
#[test]
fn a_mod_trunk_grows_through_its_blocks() {
    let Some(features) = features() else { return };
    let grown = |trunk: &str| {
        let json = tree(
            &format!(
                r#"{{"type": "{trunk}", "base_height": 3, "height_rand_a": 0, "height_rand_b": 0}}"#
            ),
            r#"{"type": "test:cap", "radius": 0, "offset": 0}"#,
            "",
            "",
        );
        let feature = features.decode_inline(&json).expect("decodes");
        let mut world = World::new(features);
        let stone = world.registry.default_state("minecraft:stone").unwrap();
        world.blocks.insert([0, 65, 0], stone);
        let mut random = LegacyRandom::new(1);
        features.place_definition(&feature, "tree", &mut world, &mut random, [0, 64, 0]);
        world.name([0, 65, 0]).to_owned()
    };
    assert_eq!(grown("test:burrow"), "minecraft:oak_log");
    assert_eq!(grown("test:column"), "minecraft:stone");
    let json = tree(
        r#"{"type": "test:column", "base_height": 3, "height_rand_a": 0, "height_rand_b": 0}"#,
        r#"{"type": "test:rooted_cap", "radius": 0, "offset": 0}"#,
        "",
        "",
    );
    assert!(features.decode_inline(&json).is_err());
}
