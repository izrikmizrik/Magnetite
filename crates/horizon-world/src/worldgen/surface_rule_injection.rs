//! Lithostitched's `add_surface_rule` worldgen modifiers: a mod's surface rule put before (or
//! after) a level's own. A modifier is a pack file `data/<ns>/lithostitched/worldgen_modifier/`
//! `<path>.json`:
//!
//! ```json
//! {"type": "lithostitched:add_surface_rule", "levels": ["minecraft:overworld"],
//!  "injection_type": "prepend", "priority": 1000, "surface_rule": {...}}
//! ```
//!
//! As Lithostitched's `SurfaceRuleManager` does, the level's rule becomes the sequence of the
//! prepended rules (by priority, then id), its own rule, then the appended ones. The rules may name
//! `lithostitched/surface_rule/` entries, which join the named material rules. Modifiers of the
//! folder's other types are left to the port tool and the biome modifiers; with no
//! `add_surface_rule` for a level its rule is untouched.
use super::DecodeError;
use serde_json::Value;
use std::collections::BTreeMap;

/// The bundle the packs' `lithostitched/worldgen_modifier/` files join.
pub const WORLDGEN_MODIFIERS: &str = "worldgen_modifiers";

/// Lithostitched's default priority (`PRIORITY_DEFAULT_CODEC`).
const DEFAULT_PRIORITY: i64 = 1000;

/// One `add_surface_rule` modifier.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceRuleInjection {
    levels: Vec<String>,
    prepend: bool,
    priority: i64,
    /// The rule, as JSON text.
    rule: String,
}

/// The `add_surface_rule` modifiers of `modifiers` (id → JSON text), in id order; other types
/// are skipped. A malformed `add_surface_rule` fails the load, naming its id.
pub fn surface_rule_injections(
    modifiers: &BTreeMap<String, String>,
) -> Result<Vec<SurfaceRuleInjection>, DecodeError> {
    let mut out = Vec::new();
    for (id, json) in modifiers {
        let value: Value = serde_json::from_str(json)?;
        if value["type"].as_str() != Some("lithostitched:add_surface_rule") {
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
        let prepend = match value.get("injection_type").and_then(Value::as_str) {
            None | Some("prepend") => true,
            Some("append") => false,
            Some(_) => return Err(bad("injection_type")),
        };
        let priority = match value.get("priority") {
            None => DEFAULT_PRIORITY,
            Some(priority) => priority.as_i64().ok_or_else(|| bad("priority"))?,
        };
        let rule = value
            .get("surface_rule")
            .ok_or_else(|| bad("surface_rule"))?;
        out.push(SurfaceRuleInjection {
            levels,
            prepend,
            priority,
            rule: rule.to_string(),
        });
    }
    // Stable: equal priorities keep id order.
    out.sort_by_key(|injection| injection.priority);
    Ok(out)
}

/// The JSON key the level's generator and noise settings carry the injected rules under.
pub(crate) const INJECTED: &str = "horizon:surface_rule_injections";

/// What `injections` add to level `level`: `{"prepend": [...], "append": [...]}`, or `None`.
pub(crate) fn for_level(injections: &[SurfaceRuleInjection], level: &str) -> Option<Value> {
    let parse = |rule: &str| serde_json::from_str::<Value>(rule).ok();
    let (mut prepend, mut append) = (Vec::new(), Vec::new());
    for injection in injections
        .iter()
        .filter(|i| i.levels.iter().any(|l| l == level))
    {
        let rule = parse(&injection.rule)?;
        if injection.prepend {
            prepend.push(rule);
        } else {
            append.push(rule);
        }
    }
    if prepend.is_empty() && append.is_empty() {
        return None;
    }
    Some(serde_json::json!({"prepend": prepend, "append": append}))
}

/// The name of the composed rule of noise settings whose own rule is `original`.
pub(crate) const COMPOSED: &str = "horizon:injected_surface_rule";

/// The named rules with the composed rule added: `injected` (from `for_level`) around the named
/// rule `original`.
pub(crate) fn composed_rules(
    rules: &BTreeMap<String, String>,
    original: &str,
    injected: &Value,
) -> Result<BTreeMap<String, String>, DecodeError> {
    let list = |key: &str| -> Result<Vec<Value>, DecodeError> {
        Ok(injected[key]
            .as_array()
            .ok_or(DecodeError::Field("surface rule injections"))?
            .clone())
    };
    let mut sequence = list("prepend")?;
    sequence.push(Value::String(original.to_owned()));
    sequence.extend(list("append")?);
    let mut rules = rules.clone();
    rules.insert(
        COMPOSED.to_owned(),
        serde_json::json!({"type": "minecraft:sequence", "sequence": sequence}).to_string(),
    );
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modifiers() -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "a:late".to_owned(),
                r#"{"type": "lithostitched:add_surface_rule", "levels": ["minecraft:overworld"],
                    "priority": 2000, "surface_rule": "a:late_rule"}"#
                    .to_owned(),
            ),
            (
                "b:early".to_owned(),
                r#"{"type": "lithostitched:add_surface_rule", "levels": ["overworld"],
                    "surface_rule": {"type": "lithostitched:reference", "rules": "b:rule"}}"#
                    .to_owned(),
            ),
            (
                "c:after".to_owned(),
                r#"{"type": "lithostitched:add_surface_rule", "levels": ["minecraft:overworld"],
                    "injection_type": "append", "surface_rule": "c:rule"}"#
                    .to_owned(),
            ),
            (
                "d:features".to_owned(),
                r##"{"type": "lithostitched:add_features", "biomes": "#x", "features": []}"##
                    .to_owned(),
            ),
        ])
    }

    #[test]
    fn prepends_by_priority_then_the_levels_own_rule_then_appends() {
        let injections = surface_rule_injections(&modifiers()).unwrap();
        assert_eq!(injections.len(), 3);
        let injected = for_level(&injections, "minecraft:overworld").unwrap();
        let rules = composed_rules(&BTreeMap::new(), "minecraft:overworld", &injected).unwrap();
        let composed: Value = serde_json::from_str(&rules[COMPOSED]).unwrap();
        assert_eq!(
            composed["sequence"],
            serde_json::json!([
                {"type": "lithostitched:reference", "rules": "b:rule"},
                "a:late_rule",
                "minecraft:overworld",
                "c:rule"
            ])
        );
        assert!(for_level(&injections, "minecraft:the_nether").is_none());
    }

    #[test]
    fn no_modifier_leaves_every_level_alone() {
        let injections = surface_rule_injections(&BTreeMap::new()).unwrap();
        assert!(for_level(&injections, "minecraft:overworld").is_none());
    }
}
