//! Tree parts a mod registers (`mod_features`): the trunk, foliage and root placers and the
//! decorators a `minecraft:tree` names by a mod's id. A part reaches the tree through
//! [`ModTreeTarget`], whose writes go through the tree's own placers' checks and providers and
//! land in the tree's layers, so the leaves' distance update and later decorators see them.
use super::{
    Layer, RootPlacer, Run, Sets, TreeDecoder, TreeFeature, TreeResult, decorator::Lists, read,
    sample_optional, trunk::TrunkPlacer,
};
use crate::heightmap::HeightmapType;
use crate::registry::{BlockRegistry, BlockStateId};
use crate::worldgen::{
    DecodeError,
    block_predicate::PredicateBlockResolver,
    feature::FeatureWorld,
    feature_graph::FeatureExecutionError,
    mod_features::{
        ModTreeNeeds, ModTreePart, ModTreePartKind, ModTreeTarget, ModWorldgenTarget, ReadOnly,
        TREE_PART_BUDGET, Target, biome_sets as biome_sets_of, mod_tree_part_types,
    },
    placement::{PlacementContext, PlacementQueryError},
    state_provider::BlockStateProvider,
    tree_blocks::{self as tb, Axis, TreeBlocks},
    value_provider::IntProvider,
};
use horizon_core::random::RandomSource;
use serde_json::value::RawValue;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Needs one part may name.
const MAX_NEEDS: usize = 256;
/// Foliage attachments one mod trunk may answer.
pub(super) const MAX_ATTACHMENTS: usize = 4096;

/// A decoded mod tree part and what it resolved.
#[derive(Clone)]
pub(crate) struct ModTreeNode {
    pub(super) id: String,
    pub(super) part: ModTreePart,
    ints: Vec<IntProvider>,
    states: Vec<BlockStateProvider>,
    biomes: Arc<[Arc<BTreeSet<crate::worldgen::biome::BiomeId>>]>,
    /// A trunk's blocks it grows through beside the replaceable ones.
    pub(super) grow_through: Option<Arc<BTreeSet<BlockStateId>>>,
}
impl std::fmt::Debug for ModTreeNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModTreeNode")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Decode the mod part `kind` names in registry `registry`, or `None` for a type no mod
/// registered there.
pub(super) fn decode(
    registry: ModTreePartKind,
    kind: &str,
    raw: &RawValue,
    decoder: &mut TreeDecoder<'_, '_>,
) -> Result<Option<Arc<ModTreeNode>>, DecodeError> {
    let Some(ty) = mod_tree_part_types().get(&(registry, kind.to_owned())) else {
        return Ok(None);
    };
    let (part, needs) = ty
        .decode(raw.get())
        .map_err(|e| DecodeError::Registry(format!("mod {} tree part {kind}: {e}", ty.owner())))?;
    let fits = match (&part, registry) {
        (ModTreePart::Trunk(_), ModTreePartKind::Trunk)
        | (ModTreePart::Foliage(_), ModTreePartKind::Foliage)
        | (ModTreePart::Root(_), ModTreePartKind::Root)
        | (ModTreePart::Decorator(_), ModTreePartKind::Decorator) => true,
        _ => false,
    };
    if !fits {
        return Err(DecodeError::Field("mod tree part of another registry"));
    }
    let ModTreeNeeds {
        int_providers,
        state_providers,
        biome_sets,
        can_grow_through,
    } = needs;
    if can_grow_through.is_some() && registry != ModTreePartKind::Trunk {
        return Err(DecodeError::Field(
            "can_grow_through of a part other than a trunk",
        ));
    }
    let grow_through = can_grow_through
        .map(|json| decoder.block_set(&RawValue::from_string(json)?))
        .transpose()?;
    if int_providers.len() > MAX_NEEDS
        || state_providers.len() > MAX_NEEDS
        || biome_sets.len() > MAX_NEEDS
    {
        return Err(DecodeError::Field("mod tree part needs"));
    }
    let ints = int_providers
        .iter()
        .map(|json| {
            let raw = RawValue::from_string(json.clone())?;
            IntProvider::decode(&raw, decoder.depth + 1, decoder.remaining)
        })
        .collect::<Result<_, _>>()?;
    let states = state_providers
        .iter()
        .map(|json| decoder.provider(&RawValue::from_string(json.clone())?))
        .collect::<Result<_, _>>()?;
    let resolver: &dyn PredicateBlockResolver = decoder.bindings;
    let biomes = biome_sets_of(&biome_sets, Some(resolver))?;
    Ok(Some(Arc::new(ModTreeNode {
        id: kind.to_owned(),
        part,
        ints,
        states,
        biomes,
        grow_through,
    })))
}

/// Which tree placers a part call writes through.
pub(super) struct Parts<'a> {
    pub trunk: Option<&'a TrunkPlacer>,
    pub root: Option<&'a RootPlacer>,
    pub lists: Option<&'a Lists>,
}

/// The tree of one part call.
struct ModTree<'a, W: FeatureWorld, R> {
    target: Target<'a, W, R, ReadOnly>,
    sets: Sets,
    track: bool,
    blocks: &'a TreeBlocks,
    /// The tree being grown; none for a fallen tree's decorators.
    tree: Option<&'a TreeFeature>,
    node: &'a ModTreeNode,
    parts: Parts<'a>,
    error: Option<FeatureExecutionError<W::Error>>,
}

/// Run `call` on part `node` with the tree's run, then hand the run's layers back. A write's
/// error, kept while the mod ran, ends the tree's run as a vanilla placer's would.
pub(super) fn with_part<W, R, T>(
    run: &mut Run<'_, W, R>,
    blocks: &TreeBlocks,
    tree: Option<&TreeFeature>,
    node: &ModTreeNode,
    parts: Parts<'_>,
    call: impl FnOnce(&mut dyn ModTreeTarget) -> Result<T, String>,
) -> TreeResult<T, W::Error>
where
    W: FeatureWorld + PlacementContext,
    R: RandomSource,
{
    let budget = std::cell::Cell::new(TREE_PART_BUDGET);
    let mut target = ModTree {
        target: Target {
            world: &mut *run.world,
            random: &mut *run.random,
            biomes: &node.biomes,
            access: &ReadOnly,
            remaining: &budget,
            error: None,
        },
        sets: std::mem::take(&mut run.sets),
        track: run.track,
        blocks,
        tree,
        node,
        parts,
        error: None,
    };
    let result = call(&mut target);
    run.sets = std::mem::take(&mut target.sets);
    if let Some(error) = target.error.take() {
        return Err(error);
    }
    if let Some(error) = target.target.error.take() {
        return Err(FeatureExecutionError::Query(error));
    }
    result.map_err(|message| {
        FeatureExecutionError::Query(PlacementQueryError::Failed(format!(
            "mod tree part {}: {message}",
            node.id
        )))
    })
}

impl<W: FeatureWorld + PlacementContext, R: RandomSource> ModTree<'_, W, R> {
    /// Run `f` on the tree's run, keeping its first error.
    fn run<T>(
        &mut self,
        f: impl FnOnce(&mut Run<'_, W, R>) -> TreeResult<T, W::Error>,
    ) -> Option<T> {
        if self.error.is_some() {
            return None;
        }
        let mut run = Run {
            world: &mut *self.target.world,
            random: &mut *self.target.random,
            sets: std::mem::take(&mut self.sets),
            track: self.track,
        };
        let result = f(&mut run);
        self.sets = run.sets;
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
}

impl<W: FeatureWorld + PlacementContext, R: RandomSource> ModTreeTarget for ModTree<'_, W, R> {
    fn sample_int(&mut self, index: u32) -> Option<i32> {
        let provider = self.node.ints.get(index as usize)?;
        provider.sample(&mut *self.target.random).ok()
    }
    fn sample_state(&mut self, index: u32, pos: [i32; 3]) -> Option<BlockStateId> {
        let provider = self.node.states.get(index as usize)?;
        self.run(|run| sample_optional(provider, run.world, run.random, pos))
            .flatten()
    }
    fn valid_tree_pos(&mut self, pos: [i32; 3]) -> bool {
        let (trunk, blocks) = (self.parts.trunk, self.blocks);
        self.run(|run| {
            let state = read(run.world, pos)?;
            Ok(match trunk {
                Some(trunk) => trunk.valid_tree_pos(blocks, state),
                None => blocks.valid_tree_pos(state),
            })
        })
        .unwrap_or(false)
    }
    fn is_free(&mut self, pos: [i32; 3]) -> bool {
        let (trunk, blocks) = (self.parts.trunk, self.blocks);
        self.run(|run| {
            let state = read(run.world, pos)?;
            Ok(match trunk {
                Some(trunk) => trunk.is_free(blocks, state),
                None => blocks.valid_tree_pos(state) || blocks.has(state, tb::LOGS),
            })
        })
        .unwrap_or(false)
    }
    fn place_log(&mut self, pos: [i32; 3], axis: Option<char>) -> bool {
        let (Some(trunk), Some(tree)) = (self.parts.trunk, self.tree) else {
            return false;
        };
        let axis = match axis {
            None => None,
            Some('x') => Some(Axis::X),
            Some('y') => Some(Axis::Y),
            Some('z') => Some(Axis::Z),
            Some(_) => return false,
        };
        self.run(|run| trunk.place_log(run, tree, pos, axis))
            .unwrap_or(false)
    }
    fn place_below_trunk(&mut self, pos: [i32; 3]) {
        if let (Some(_), Some(tree)) = (self.parts.trunk, self.tree) {
            self.run(|run| TrunkPlacer::place_below_trunk(run, tree, pos));
        }
    }
    fn place_leaf(&mut self, pos: [i32; 3]) -> bool {
        let Some(tree) = self.tree else {
            return false;
        };
        self.run(|run| tree.try_place_leaf(run, pos))
            .unwrap_or(false)
    }
    fn place_root(&mut self, pos: [i32; 3]) {
        if let (Some(root), Some(tree)) = (self.parts.root, self.tree) {
            self.run(|run| root.place_root(run, tree, pos));
        }
    }
    fn can_place_root(&mut self, pos: [i32; 3]) -> bool {
        let (Some(root), Some(tree)) = (self.parts.root, self.tree) else {
            return false;
        };
        self.run(|run| root.can_place_root(run, tree, pos))
            .unwrap_or(false)
    }
    fn set_decoration(&mut self, pos: [i32; 3], state: BlockStateId) -> bool {
        if self.parts.lists.is_none() {
            return false;
        }
        self.run(|run| run.set(Layer::Decoration, pos, state))
            .is_some()
    }
    fn logs(&mut self) -> Vec<[i32; 3]> {
        self.parts.lists.map_or(Vec::new(), |l| l.logs.clone())
    }
    fn leaves(&mut self) -> Vec<[i32; 3]> {
        self.parts.lists.map_or(Vec::new(), |l| l.leaves.clone())
    }
    fn roots(&mut self) -> Vec<[i32; 3]> {
        self.parts.lists.map_or(Vec::new(), |l| l.roots.clone())
    }
}

impl<W: FeatureWorld + PlacementContext, R: RandomSource> ModWorldgenTarget for ModTree<'_, W, R> {
    fn registry(&self) -> Option<&BlockRegistry> {
        self.target.registry()
    }
    fn next_int(&mut self, bound: i32) -> Option<i32> {
        self.target.next_int(bound)
    }
    fn next_long(&mut self) -> i64 {
        self.target.next_long()
    }
    fn next_float(&mut self) -> f32 {
        self.target.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.target.next_double()
    }
    fn next_boolean(&mut self) -> bool {
        self.target.next_boolean()
    }
    fn block(&mut self, position: [i32; 3]) -> Option<BlockStateId> {
        self.target.block(position)
    }
    fn set_block(&mut self, position: [i32; 3], state: BlockStateId, flags: i32) -> bool {
        self.target.set_block(position, state, flags)
    }
    fn height(&mut self, kind: HeightmapType, x: i32, z: i32) -> Option<i32> {
        self.target.height(kind, x, z)
    }
    fn min_y(&mut self) -> Option<i32> {
        self.target.min_y()
    }
    fn max_y(&mut self) -> Option<i32> {
        self.target.max_y()
    }
    fn sea_level(&mut self) -> Option<i32> {
        self.target.sea_level()
    }
    fn seed(&mut self) -> Option<i64> {
        self.target.seed()
    }
    fn biome_in(&mut self, set: usize, position: [i32; 3]) -> bool {
        self.target.biome_in(set, position)
    }
    fn block_matches_tag(&mut self, position: [i32; 3], tag: &str) -> bool {
        self.target.block_matches_tag(position, tag)
    }
    fn sample_noise(&mut self, id: &str, at: [f64; 3]) -> Option<f64> {
        self.target.sample_noise(id, at)
    }
    fn sample_router(&mut self, field: &str, position: [i32; 3]) -> Option<f64> {
        self.target.sample_router(field, position)
    }
    fn structure_near(&mut self, position: [i32; 3], range: i32, structures: &[&str]) -> bool {
        self.target.structure_near(position, range, structures)
    }
    fn place_feature(&mut self, index: usize, position: [i32; 3]) -> Result<bool, String> {
        self.target.place_feature(index, position)
    }
    fn charge(&mut self, units: u32) -> bool {
        self.target.charge(units)
    }
}

#[cfg(test)]
#[path = "modded_tests.rs"]
mod tests;
