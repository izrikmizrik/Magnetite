//! Noise router wrappers: a mod's density function in place of one field of a level's noise
//! router or aquifers, holding the field's own function where it names
//! `{"type": "horizon:wrapped_marker"}`. Lithostitched's `wrapNoiseRouter` (Regions Unexplored
//! keeps aquifers out of its Inferno with one). A wrapper is a worldgen modifier, a pack file
//! `data/<ns>/lithostitched/worldgen_modifier/<path>.json` or a mod's declaration:
//!
//! ```json
//! {"type": "horizon:wrap_noise_router", "levels": ["minecraft:overworld"],
//!  "target": "fluid_level_floodedness", "priority": 1000,
//!  "wrapper_function": {"type": "minecraft:range_choice", "input": "mymod:weight",
//!   "min_inclusive": 0.001, "max_exclusive": 64, "when_in_range": 0,
//!   "when_out_of_range": {"type": "horizon:wrapped_marker"}}}
//! ```
//!
//! Wrappers apply by priority, then id, each around what the earlier ones left. A target the
//! level's settings lack (a level without aquifers) is skipped. With no wrapper for a level its
//! settings are untouched.
use super::DecodeError;
use serde_json::Value;
use std::collections::BTreeMap;

/// The modifier type.
pub const WRAP_NOISE_ROUTER: &str = "horizon:wrap_noise_router";
/// Where a wrapper holds the field's own function.
pub const WRAPPED_MARKER: &str = "horizon:wrapped_marker";
/// The key a level's generator carries its wrappers under, from the level to its settings.
pub const WRAPPERS: &str = "horizon:noise_router_wrappers";
/// The noise router's fields.
pub const ROUTER_FIELDS: [&str; 8] = [
    "temperature",
    "vegetation",
    "continents",
    "erosion",
    "depth",
    "ridges",
    "chunk_surface_level",
    "final_density",
];
/// The aquifers' fields.
pub const AQUIFER_FIELDS: [&str; 6] = [
    "barrier",
    "exclusion",
    "fluid_level_floodedness",
    "fluid_level_spread",
    "lava",
    "surface_level",
];
/// Lithostitched's default priority.
const DEFAULT_PRIORITY: i64 = 1000;
/// How deep a wrapper's JSON may nest.
const MAX_DEPTH: usize = 256;

/// One wrapper.
#[derive(Clone, Debug, PartialEq)]
pub struct RouterWrapper {
    levels: Vec<String>,
    target: String,
    priority: i64,
    function: Value,
}

/// The wrappers of `modifiers` (id → JSON text), by priority then id; other types are skipped.
/// A malformed wrapper fails the load, naming its id.
pub fn router_wrappers(
    modifiers: &BTreeMap<String, String>,
) -> Result<Vec<RouterWrapper>, DecodeError> {
    let mut out = Vec::new();
    for (id, json) in modifiers {
        let value: Value = serde_json::from_str(json)?;
        if value["type"].as_str() != Some(WRAP_NOISE_ROUTER) {
            continue;
        }
        let bad = |what: &str| DecodeError::Registry(format!("worldgen modifier {id}: {what}"));
        let levels = value["levels"]
            .as_array()
            .ok_or_else(|| bad("levels"))?
            .iter()
            .map(|level| {
                let level = level.as_str().ok_or_else(|| bad("levels"))?;
                Ok(if level.contains(':') {
                    level.to_owned()
                } else {
                    format!("minecraft:{level}")
                })
            })
            .collect::<Result<_, DecodeError>>()?;
        let target = value["target"].as_str().ok_or_else(|| bad("target"))?;
        if !ROUTER_FIELDS.contains(&target) && !AQUIFER_FIELDS.contains(&target) {
            return Err(bad("target is not a noise router or aquifer field"));
        }
        let priority = match value.get("priority") {
            None => DEFAULT_PRIORITY,
            Some(priority) => priority.as_i64().ok_or_else(|| bad("priority"))?,
        };
        let function = value
            .get("wrapper_function")
            .filter(|f| depth(f) <= MAX_DEPTH)
            .ok_or_else(|| bad("wrapper_function"))?
            .clone();
        out.push(RouterWrapper {
            levels,
            target: target.to_owned(),
            priority,
            function,
        });
    }
    // Stable: equal priorities keep id order.
    out.sort_by_key(|wrapper| wrapper.priority);
    Ok(out)
}

fn depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// The wrappers of `level`, as its generator carries them; `None` without any.
pub fn for_level(wrappers: &[RouterWrapper], level: &str) -> Option<Value> {
    let chosen: Vec<Value> = wrappers
        .iter()
        .filter(|w| w.levels.iter().any(|l| l == level))
        .map(|w| serde_json::json!({"target": w.target, "function": w.function}))
        .collect();
    (!chosen.is_empty()).then_some(Value::Array(chosen))
}

/// Wraps `settings`' fields with `carried` ([`for_level`]'s answer), in order.
pub fn wrap(settings: &mut Value, carried: &Value) -> Result<(), DecodeError> {
    let wrappers = carried
        .as_array()
        .ok_or(DecodeError::Field("noise router wrappers"))?;
    for wrapper in wrappers {
        let target = wrapper["target"]
            .as_str()
            .ok_or(DecodeError::Field("noise router wrapper target"))?;
        let owner = if ROUTER_FIELDS.contains(&target) {
            "noise_router"
        } else {
            "aquifers"
        };
        let Some(field) = settings
            .get_mut(owner)
            .and_then(|o| o.as_object_mut())
            .and_then(|o| o.get_mut(target))
        else {
            continue;
        };
        let own = field.take();
        let mut function = wrapper["function"].clone();
        substitute(&mut function, &own);
        *field = function;
    }
    Ok(())
}

/// Puts `own` in place of every marker in `function`.
fn substitute(function: &mut Value, own: &Value) {
    match function {
        Value::Object(map) if map.get("type").and_then(Value::as_str) == Some(WRAPPED_MARKER) => {
            *function = own.clone();
        }
        Value::Object(map) => map.values_mut().for_each(|v| substitute(v, own)),
        Value::Array(items) => items.iter_mut().for_each(|v| substitute(v, own)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn modifiers(entries: &[(&str, Value)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(id, v)| ((*id).to_owned(), v.to_string()))
            .collect()
    }

    /// Wrappers apply by priority then id, each around the earlier ones' result; a router
    /// field and an aquifer field are both reached; a level without aquifers skips them.
    #[test]
    fn wrappers_nest_in_order_around_the_fields() {
        let marker = json!({"type": WRAPPED_MARKER});
        let wrappers = router_wrappers(&modifiers(&[
            (
                "b:outer",
                json!({"type": WRAP_NOISE_ROUTER, "levels": ["overworld"], "target": "final_density",
                       "wrapper_function": {"type": "minecraft:abs", "argument": marker}}),
            ),
            (
                "a:inner",
                json!({"type": WRAP_NOISE_ROUTER, "levels": ["minecraft:overworld"], "target": "final_density",
                       "priority": 10, "wrapper_function": {"type": "minecraft:cube", "argument": marker}}),
            ),
            (
                "c:flood",
                json!({"type": WRAP_NOISE_ROUTER, "levels": ["minecraft:overworld", "minecraft:nether"],
                       "target": "fluid_level_floodedness",
                       "wrapper_function": {"type": "minecraft:range_choice", "input": "c:weight",
                           "min_inclusive": 0.001, "max_exclusive": 64.0, "when_in_range": 0.0,
                           "when_out_of_range": marker}}),
            ),
            (
                "d:other",
                json!({"type": "horizon:add_surface_rule"}),
            ),
        ]))
        .unwrap();
        assert_eq!(wrappers.len(), 3);
        let mut overworld = json!({
            "noise_router": {"final_density": "minecraft:base", "depth": 1.0},
            "aquifers": {"fluid_level_floodedness": "minecraft:flood"},
        });
        wrap(
            &mut overworld,
            &for_level(&wrappers, "minecraft:overworld").unwrap(),
        )
        .unwrap();
        assert_eq!(
            overworld["noise_router"]["final_density"],
            json!({"type": "minecraft:abs", "argument": {"type": "minecraft:cube", "argument": "minecraft:base"}})
        );
        assert_eq!(overworld["noise_router"]["depth"], json!(1.0));
        assert_eq!(
            overworld["aquifers"]["fluid_level_floodedness"]["when_out_of_range"],
            json!("minecraft:flood")
        );
        let mut nether = json!({"noise_router": {"final_density": "minecraft:nether"}});
        let before = nether.clone();
        wrap(
            &mut nether,
            &for_level(&wrappers, "minecraft:nether").unwrap(),
        )
        .unwrap();
        assert_eq!(nether, before);
        assert!(for_level(&wrappers, "minecraft:the_end").is_none());
    }

    /// A wrapper naming no field of the router or the aquifers, or with no function or levels,
    /// fails the load naming its id.
    #[test]
    fn a_malformed_wrapper_is_refused() {
        for bad in [
            json!({"type": WRAP_NOISE_ROUTER, "levels": ["overworld"], "target": "sea_level",
                   "wrapper_function": 0.0}),
            json!({"type": WRAP_NOISE_ROUTER, "levels": ["overworld"], "target": "depth"}),
            json!({"type": WRAP_NOISE_ROUTER, "target": "depth", "wrapper_function": 0.0}),
        ] {
            let error = router_wrappers(&modifiers(&[("m:bad", bad)])).unwrap_err();
            assert!(format!("{error:?}").contains("m:bad"), "{error:?}");
        }
    }
}
