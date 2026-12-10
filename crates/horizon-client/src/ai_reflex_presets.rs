//! Ready reflexes: sets of rules an AI player starts with or its model picks by name (`set_reflexes` with
//! `preset`), then changes as it likes. Each is the JSON `set_reflexes` takes, so a preset is only a
//! starting point, read by the same `parse_rules`, never a rule of its own.
//!
//! The order is the priority: the first rule that fires acts. Every set puts staying alive first (lava,
//! fire, an arrow coming), then its own trade.

use serde_json::{Value, json};

/// The presets: name, what it is for, its rules.
pub fn presets() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "survivor",
            "balanced: stays alive, fights what comes close, eats, keeps out of trouble",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "burning", "do": "flee_to_water" },
                { "when": "arrow_incoming", "value": 8, "do": "dodge" },
                { "when": "health_below", "value": 6, "do": "retreat" },
                { "when": "hostile_within", "value": 4, "do": "fight" },
                { "when": "hunger_below", "value": 14, "do": "eat" },
            ]),
        ),
        (
            "fighter",
            "goes for hostiles in reach with crits and its shield, backs off only when nearly dead",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "arrow_incoming", "value": 6, "do": "block" },
                { "when": "health_below", "value": 4, "do": "retreat" },
                { "when": "hostile_within", "value": 12, "do": "fight" },
                { "when": "hunger_below", "value": 8, "do": "eat" },
            ]),
        ),
        (
            "builder",
            "keeps building: only defends itself up close, eats when hungry",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "burning", "do": "flee_to_water" },
                { "when": "arrow_incoming", "value": 6, "do": "dodge" },
                { "when": "hostile_within", "value": 2.5, "do": "fight" },
                { "when": "health_below", "value": 8, "do": "retreat" },
                { "when": "hunger_below", "value": 12, "do": "eat" },
            ]),
        ),
        (
            "miner",
            "for caves and mines: careful with lava, fights in tunnels, eats often",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "burning", "do": "flee_to_water" },
                { "when": "arrow_incoming", "value": 8, "do": "block" },
                { "when": "hostile_within", "value": 5, "do": "fight" },
                { "when": "health_below", "value": 8, "do": "retreat" },
                { "when": "hunger_below", "value": 16, "do": "eat" },
            ]),
        ),
        (
            "explorer",
            "travels: dodges, runs from what it doesn't need to fight, keeps fed",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "burning", "do": "flee_to_water" },
                { "when": "arrow_incoming", "value": 10, "do": "dodge" },
                { "when": "hostile_within", "value": 6, "do": "retreat" },
                { "when": "hunger_below", "value": 14, "do": "eat" },
            ]),
        ),
        (
            "peaceful",
            "never attacks: dodges, blocks and walks away",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "burning", "do": "flee_to_water" },
                { "when": "arrow_incoming", "value": 8, "do": "block" },
                { "when": "hostile_within", "value": 8, "do": "retreat" },
                { "when": "hunger_below", "value": 14, "do": "eat" },
            ]),
        ),
        (
            "guard",
            "protects a place or the players near it: fights anything hostile it sees, holds its ground",
            json!([
                { "when": "in_lava", "do": "drink" },
                { "when": "arrow_incoming", "value": 6, "do": "block" },
                { "when": "health_below", "value": 3, "do": "retreat" },
                { "when": "hostile_within", "value": 20, "do": "fight" },
                { "when": "health_below", "value": 12, "do": "eat" },
            ]),
        ),
    ]
}

/// A preset's rules by name.
pub fn preset(name: &str) -> Option<Value> {
    presets()
        .into_iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, _, rules)| rules)
}

/// The presets in words, for the model's tool description.
pub fn described() -> String {
    presets()
        .iter()
        .map(|(n, what, _)| format!("{n} ({what})"))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_reflex::{Do, When, parse_rules};

    #[test]
    fn every_preset_reads_and_puts_staying_alive_first() {
        for (name, _, rules) in presets() {
            let parsed = parse_rules(&rules).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(parsed[0].when, When::InLava, "{name}: lava first");
            assert!(
                parsed.iter().any(|r| r.act == Do::Eat),
                "{name}: it keeps fed"
            );
        }
        assert!(preset("survivor").is_some() && preset("berserk").is_none());
    }

    #[test]
    fn peaceful_never_fights_and_guard_does() {
        let peaceful = parse_rules(&preset("peaceful").unwrap()).unwrap();
        assert!(peaceful.iter().all(|r| r.act != Do::Fight));
        let guard = parse_rules(&preset("guard").unwrap()).unwrap();
        assert!(
            guard
                .iter()
                .any(|r| r.act == Do::Fight && r.when == When::HostileWithin(20.0))
        );
        assert!(described().contains("builder (keeps building"));
    }
}
