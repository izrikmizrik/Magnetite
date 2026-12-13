//! Worker adapters for mods' tree parts (native and wasm alike): the mods' trunk, foliage and
//! root placer types and tree decorator types as the engine's, handed over before any world
//! opens.
use super::native_feature_types::Context;
use horizon_world::registry::BlockStateId;
use horizon_world::worldgen::mod_features::{
    ModFoliageAttachment, ModFoliagePlacer, ModRootPlacer, ModTreeDecorator, ModTreeNeeds,
    ModTreePart, ModTreePartKind, ModTreePartType, ModTreePartTypes, ModTreeTarget,
    ModTrunkPlacer, install_mod_tree_part_types,
};
use mod_api::{BlockState, FeatureContext, FoliageAttachment, TreeContext, TreePartNeeds};
use std::sync::Arc;

fn needs(needs: TreePartNeeds) -> ModTreeNeeds {
    ModTreeNeeds {
        int_providers: needs.int_providers,
        state_providers: needs.state_providers,
        biome_sets: needs.biome_sets,
        can_grow_through: needs.can_grow_through,
    }
}

/// One mod type of any of the four registries.
enum Ty {
    Trunk(Arc<dyn mod_api::TrunkPlacerType>),
    Foliage(Arc<dyn mod_api::FoliagePlacerType>),
    Root(Arc<dyn mod_api::RootPlacerType>),
    Decorator(Arc<dyn mod_api::TreeDecoratorType>),
}
struct TypeAdapter {
    mod_id: &'static str,
    ty: Ty,
}
impl ModTreePartType for TypeAdapter {
    fn owner(&self) -> &str {
        self.mod_id
    }
    fn decode(&self, json: &str) -> Result<(ModTreePart, ModTreeNeeds), String> {
        Ok(match &self.ty {
            Ty::Trunk(ty) => {
                let (part, n) = ty.decode(json)?;
                (ModTreePart::Trunk(Arc::new(Trunk(part))), needs(n))
            }
            Ty::Foliage(ty) => {
                let (part, n) = ty.decode(json)?;
                (ModTreePart::Foliage(Arc::new(Foliage(part))), needs(n))
            }
            Ty::Root(ty) => {
                let (part, n) = ty.decode(json)?;
                (ModTreePart::Root(Arc::new(Root(part))), needs(n))
            }
            Ty::Decorator(ty) => {
                let (part, n) = ty.decode(json)?;
                (ModTreePart::Decorator(Arc::new(Decorator(part))), needs(n))
            }
        })
    }
}

/// The engine's tree of one call, as a [`TreeContext`].
type Tree<'a> = Context<'a, dyn ModTreeTarget + 'a>;

fn tree(target: &mut dyn ModTreeTarget) -> Result<Tree<'_>, String> {
    Context::new(target)
}

impl TreeContext for Tree<'_> {
    fn world(&mut self) -> &mut dyn FeatureContext {
        self
    }
    fn sample_int(&mut self, index: u32) -> Option<i32> {
        self.target.sample_int(index)
    }
    fn sample_state(&mut self, index: u32, pos: [i32; 3]) -> Option<BlockState> {
        let state = self.target.sample_state(index, pos)?;
        self.worker.index.to_api(state).ok()
    }
    fn valid_tree_pos(&mut self, pos: [i32; 3]) -> bool {
        self.target.valid_tree_pos(pos)
    }
    fn is_free(&mut self, pos: [i32; 3]) -> bool {
        self.target.is_free(pos)
    }
    fn place_log(&mut self, pos: [i32; 3], axis: Option<char>) -> bool {
        self.target.place_log(pos, axis)
    }
    fn place_below_trunk(&mut self, pos: [i32; 3]) {
        self.target.place_below_trunk(pos)
    }
    fn place_leaf(&mut self, pos: [i32; 3]) -> bool {
        self.target.place_leaf(pos)
    }
    fn place_root(&mut self, pos: [i32; 3]) {
        self.target.place_root(pos)
    }
    fn can_place_root(&mut self, pos: [i32; 3]) -> bool {
        self.target.can_place_root(pos)
    }
    fn set_decoration(&mut self, pos: [i32; 3], state: BlockState) -> bool {
        let Ok(state): Result<BlockStateId, _> = self.worker.index.to_engine(state) else {
            return false;
        };
        self.target.set_decoration(pos, state)
    }
    fn logs(&mut self) -> Vec<[i32; 3]> {
        self.target.logs()
    }
    fn leaves(&mut self) -> Vec<[i32; 3]> {
        self.target.leaves()
    }
    fn roots(&mut self) -> Vec<[i32; 3]> {
        self.target.roots()
    }
}

struct Trunk(Arc<dyn mod_api::TrunkPlacer>);
impl ModTrunkPlacer for Trunk {
    fn place_trunk(
        &self,
        target: &mut dyn ModTreeTarget,
        free_tree_height: i32,
        origin: [i32; 3],
    ) -> Result<Vec<ModFoliageAttachment>, String> {
        let attachments = self
            .0
            .place_trunk(&mut tree(target)?, free_tree_height, origin)?;
        Ok(attachments
            .into_iter()
            .map(|a| ModFoliageAttachment {
                pos: a.pos,
                radius_offset: a.radius_offset,
                double_trunk: a.double_trunk,
            })
            .collect())
    }
}

struct Foliage(Arc<dyn mod_api::FoliagePlacer>);
impl ModFoliagePlacer for Foliage {
    fn foliage_height(
        &self,
        target: &mut dyn ModTreeTarget,
        tree_height: i32,
    ) -> Result<i32, String> {
        self.0.foliage_height(&mut tree(target)?, tree_height)
    }
    fn foliage_radius(
        &self,
        target: &mut dyn ModTreeTarget,
        trunk_height: i32,
        radius: i32,
    ) -> Result<i32, String> {
        self.0.foliage_radius(&mut tree(target)?, trunk_height, radius)
    }
    fn create_foliage(
        &self,
        target: &mut dyn ModTreeTarget,
        max_free_tree_height: i32,
        attachment: ModFoliageAttachment,
        foliage_height: i32,
        foliage_radius: i32,
        offset: i32,
    ) -> Result<(), String> {
        let attachment = FoliageAttachment {
            pos: attachment.pos,
            radius_offset: attachment.radius_offset,
            double_trunk: attachment.double_trunk,
        };
        self.0.create_foliage(
            &mut tree(target)?,
            max_free_tree_height,
            attachment,
            foliage_height,
            foliage_radius,
            offset,
        )
    }
}

struct Root(Arc<dyn mod_api::RootPlacer>);
impl ModRootPlacer for Root {
    fn place_roots(
        &self,
        target: &mut dyn ModTreeTarget,
        origin: [i32; 3],
        trunk_origin: [i32; 3],
    ) -> Result<bool, String> {
        self.0.place_roots(&mut tree(target)?, origin, trunk_origin)
    }
}

struct Decorator(Arc<dyn mod_api::TreeDecorator>);
impl ModTreeDecorator for Decorator {
    fn place(&self, target: &mut dyn ModTreeTarget) -> Result<(), String> {
        self.0.place(&mut tree(target)?)
    }
}

fn installed_tree_part_types() -> ModTreePartTypes {
    let mut types = ModTreePartTypes::new();
    let mut add = |kind, id: &str, mod_id, ty| {
        types.insert(
            (kind, id.to_owned()),
            Arc::new(TypeAdapter { mod_id, ty }) as Arc<dyn ModTreePartType>,
        );
    };
    for (id, mod_id, ty) in mod_api::__private::trunk_placer_type_declarations() {
        add(ModTreePartKind::Trunk, id, mod_id, Ty::Trunk(ty));
    }
    for (id, mod_id, ty) in mod_api::__private::foliage_placer_type_declarations() {
        add(ModTreePartKind::Foliage, id, mod_id, Ty::Foliage(ty));
    }
    for (id, mod_id, ty) in mod_api::__private::root_placer_type_declarations() {
        add(ModTreePartKind::Root, id, mod_id, Ty::Root(ty));
    }
    for (id, mod_id, ty) in mod_api::__private::tree_decorator_type_declarations() {
        add(ModTreePartKind::Decorator, id, mod_id, Ty::Decorator(ty));
    }
    types
}

/// Hand the tree part types the mods registered to the engine, before any world opens.
pub(in crate::game) fn install() {
    if install_mod_tree_part_types(installed_tree_part_types()).is_err() {
        log::warn!("Mod tree part types already installed; keeping the first table");
    }
}
