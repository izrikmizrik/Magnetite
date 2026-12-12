# Feature types, placement modifiers and block state providers

Register a `FeatureType` to place features whose JSON names your type, and a
`PlacementModifierType` for placement modifiers. For example, a configured feature
`{"type": "mymod:pillar", "height": 4}` runs your `mymod:pillar` type, and a placed feature
with `{"type": "mymod:noise_count"}` in its `placement` list runs your modifier:

```rust,ignore
fn register(&self, registrar: &mut dyn Registrar) {
    registrar.register_feature_type("mymod:pillar", Arc::new(PillarType));
    registrar.register_placement_modifier_type("mymod:noise_count", Arc::new(NoiseCountType));
}
```

Use an ID in your mod's namespace. A duplicate ID, an ID in another mod's namespace, or an
invalid name stops startup with a message naming your mod. Both work for native mods and for
`mod.wasm`.

## Decoding

`FeatureType::decode(&self, json: &str)` receives the whole configured feature object as JSON
text, `type` included, each time worldgen data loads. Return `DecodedFeature::new(feature)`, or
an `Err` to refuse the feature JSON with your type's ID and message. Decoding is not per chunk:
read your settings once and keep them in the feature.

A feature that places other placed features lists them in `DecodedFeature::placed_features`,
each a placed feature ID (`"minecraft:trees_plains"`) or a whole inline placed feature object as
JSON text. The game resolves them through the data packs once and refuses the JSON on an
unknown ID. A feature that tests biomes lists holder sets in `biome_sets`
(`"\"#minecraft:is_forest\""`). Both lists are indexed by `FeatureContext::place_feature` and
`FeatureContext::biome_in`, and hold at most 1024 entries.

`PlacementModifierType::decode` works the same way and returns a `DecodedPlacementModifier`. A
modifier has no nested placed features.

## Placing

`Feature::place(&self, context, origin)` is vanilla's `Feature.place`. Return `Ok(true)` when
something was placed and `Ok(false)` when not; writes stay either way, as in vanilla. Return
`Err` only for a broken config: it ends the decoration run of this placed feature and is logged
with your type's ID.

`PlacementModifier::modify(&self, context, position)` returns the output positions in order.
Duplicates are kept and every output runs the rest of the chain depth first, as vanilla's
`FeaturePlacer` does. Writes and nested features are refused inside a modifier. At most 65,536
positions.

| `FeatureContext` method | Purpose |
|---|---|
| `random` | The caller's random, shared with the chain's other modifiers and nested features in call order |
| `block`, `set_block`, `is_air`, `block_in_tag` | Read and write blocks; `set_block` takes vanilla's flags (2, or 3 for neighbour updates) |
| `state`, `state_with`, `metadata` | Resolve block states and read block metadata |
| `height`, `min_y`, `max_y`, `sea_level`, `seed` | Heightmaps, level bounds and the world seed |
| `biome_in` | Test a decoded biome set at a position |
| `noise` | The world's seeded noise by `worldgen/noise` id at a point (Lithostitched's `noise_slope`) |
| `noise_router` | The dimension's noise router field (`temperature`, `vegetation`, ...) at a block (`sample_noise_router`) |
| `in_structure` | Whether a structure piece lies within a search range of a block (`in_structure`) |
| `place_feature` | Place a decoded placed feature, modifiers and all, on the same random and budget |
| `charge` | Spend work units; `false` once the run's budget is spent |

During decoration the readable region is the chunk and its neighbours, as vanilla's
`WorldGenRegion` allows. A read outside it answers `None` and a write answers `false`; nothing
loads. Each write spends one of the run's 65,536 work units; a loop that writes nothing should
`charge` for its steps.

`noise`, `noise_router` and `in_structure` answer during decoration. `in_structure` sees the
structures whose starts the decorated chunk references. On the live level (saplings, commands)
the noises and router answer `None` and `in_structure` answers `false`.

Features and modifiers run on worldgen worker threads. They must be `Send + Sync`, keep no
mutable state, and draw only from the context's random, so that the same seed gives the same
world on every thread and machine. Wasm calls share the dependency group's store lock.

## Block state providers

Register a `BlockStateProviderType` with `register_block_state_provider_type` to give features
a provider of your own: any provider a feature names (`state_provider`, a tree's
`trunk_provider`, a vegetation patch's `ground_state`, a rule-based provider's `then`) can be
`{"type": "mymod:ground_cover", ...}`. `decode` returns a `DecodedBlockStateProvider`, which may
list `biome_sets`. `BlockStateProvider::state(context, position)` is vanilla's
`getOptionalState`: return `Ok(Some(state))`, or `Ok(None)` to keep the block already there.
It draws from the calling feature's random and reads through the same `FeatureContext`; writes
and nested features are refused.

## Data-pack surface rules and carvers

These need no code; they are read from data packs and mods' data.

- A Lithostitched `add_surface_rule` worldgen modifier
  (`data/<ns>/lithostitched/worldgen_modifier/**.json`) puts its `surface_rule` before
  (`"injection_type": "prepend"`, the default) or after (`"append"`) the dimension's own
  rules, for each level in `levels`, ordered by `priority` (default 1000).
- A mod's own `data/<ns>/lithostitched/` folders count like a data pack's.
- Named rules in `data/<ns>/lithostitched/surface_rule/` are referenced with
  `{"type": "lithostitched:reference", "rules": "<id>"}`, or a list of IDs for a sequence.
- Surface conditions `lithostitched:all_of` and `lithostitched:any_of` (`conditions`),
  `lithostitched:biome` (`biomes`, a holder set) and `lithostitched:slope`
  (`height_difference: [min, max]`, the largest height step to a neighbouring column).
- The Lithostitched structure processor condition `lithostitched:matching_biomes` (`biomes`, a
  holder set; `position` `block`, the default, or `piece`) tests the biome at the block or at
  the piece's position.
- Carvers count blocks in `#horizon:carver_surface` as grass, besides vanilla's grass block and
  mycelium: carving one restores the biome's top block on the subsoil exposed below it. Blocks
  in `#horizon:carver_subsoil` count as that subsoil, besides dirt. Without these tags, carving
  is vanilla's. A content mod may ship both tags (`data/horizon/tags/block/carver_surface.json`
  and `carver_subsoil.json`).

Without mod feature types, modifiers, surface rule modifiers or the carver tags, generation is
unchanged from vanilla.
