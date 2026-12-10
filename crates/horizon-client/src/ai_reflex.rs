//! The AI player's reflexes: what it does at once, every tick, from what it sees (`ai_vision`), while the model
//! only watches over them. Its rules come from the model (`set_reflexes`) and run here, never waiting for it.
//! A reflex judges what it sees itself: whether an arrow will hit, and when, is its question, from the
//! sighting's position and motion as perceived (with their error), not the vision's.

/// Whether something moving from `at` with `velocity` passes through the box `lo`..`hi` (grown by `margin`)
/// within `ticks`: the reflex's question for an arrow (straight, as a tick's look ahead is).
pub fn will_hit(
    at: [f64; 3],
    velocity: [f64; 3],
    lo: [f64; 3],
    hi: [f64; 3],
    margin: f64,
    ticks: f64,
) -> Option<f64> {
    let speed =
        (velocity[0] * velocity[0] + velocity[1] * velocity[1] + velocity[2] * velocity[2]).sqrt();
    if speed == 0.0 {
        return None;
    }
    let dir = velocity.map(|v| v / speed);
    let lo = lo.map(|v| v - margin);
    let hi = hi.map(|v| v + margin);
    crate::ai_vision::hit_box(at, dir, lo, hi, speed * ticks).map(|d| d / speed)
}

/// When a rule fires.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// A hostile mob seen within this many blocks.
    HostileWithin(f64),
    /// An arrow (or another projectile) seen that will hit within this many ticks.
    ArrowIncoming(f64),
    HealthBelow(f64),
    HungerBelow(f64),
    Burning,
    Falling,
    InLava,
}

/// What a rule does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Fight the nearest hostile: jump, then hit as it falls (a crit), when the weapon is ready.
    Fight,
    /// Step away from the nearest hostile.
    Retreat,
    /// Step aside, across the incoming projectile's path.
    Dodge,
    /// Raise the shield.
    Block,
    Eat,
    Drink,
    FleeToWater,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub when: When,
    pub act: Do,
}

/// The most rules a model may set.
pub const MAX_RULES: usize = 32;

/// The rules from the model's `set_reflexes`: `[{"when": "hostile_within", "value": 6, "do": "fight"}, ...]`.
pub fn parse_rules(rules: &serde_json::Value) -> Result<Vec<Rule>, String> {
    let list = rules.as_array().ok_or("rules is a list")?;
    if list.len() > MAX_RULES {
        return Err(format!("{MAX_RULES} rules at most"));
    }
    list.iter()
        .map(|r| {
            let value = r["value"].as_f64();
            let need = |what: &str| {
                value
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or(format!("{what} needs a value"))
            };
            let when = match r["when"].as_str().unwrap_or_default() {
                "hostile_within" => When::HostileWithin(need("hostile_within")?.min(32.0)),
                "arrow_incoming" => When::ArrowIncoming(need("arrow_incoming")?.min(40.0)),
                "health_below" => When::HealthBelow(need("health_below")?),
                "hunger_below" => When::HungerBelow(need("hunger_below")?),
                "burning" => When::Burning,
                "falling" => When::Falling,
                "in_lava" => When::InLava,
                other => return Err(format!("no condition {other:?}")),
            };
            let act = match r["do"].as_str().unwrap_or_default() {
                "fight" => Do::Fight,
                "retreat" => Do::Retreat,
                "dodge" => Do::Dodge,
                "block" => Do::Block,
                "eat" => Do::Eat,
                "drink" => Do::Drink,
                "flee_to_water" => Do::FleeToWater,
                other => return Err(format!("no action {other:?}")),
            };
            Ok(Rule { when, act })
        })
        .collect()
}

/// The body as a reflex sees it this tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub feet: [f64; 3],
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    pub velocity: [f64; 3],
    pub on_ground: bool,
    pub health: f64,
    pub food: f64,
    pub burning: bool,
    pub in_lava: bool,
    /// The middle of the water cell nearest it (looked for while it burns), for `flee_to_water`.
    pub water: Option<[f64; 3]>,
    /// The weapon's attack is ready again (its cooldown full).
    pub attack_ready: bool,
}

/// What the body does this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Attack(i32),
    Jump,
    /// A step in this horizontal direction (unit).
    Step([f64; 2]),
    Block,
    Eat,
    Drink,
    /// Wait for the moment (the cooldown, the fall of a jump).
    Wait,
}

/// The hostile mobs (`minecraft:zombie`...) reflexes fight and flee.
pub fn hostile(kind: &str) -> bool {
    matches!(
        kind.trim_start_matches("minecraft:"),
        "zombie"
            | "husk"
            | "drowned"
            | "skeleton"
            | "stray"
            | "bogged"
            | "spider"
            | "cave_spider"
            | "creeper"
            | "witch"
            | "pillager"
            | "vindicator"
            | "evoker"
            | "ravager"
            | "slime"
            | "magma_cube"
            | "phantom"
            | "blaze"
            | "ghast"
            | "wither_skeleton"
            | "piglin_brute"
            | "hoglin"
            | "zoglin"
            | "zombie_villager"
            | "enderman"
            | "endermite"
            | "silverfish"
            | "guardian"
            | "elder_guardian"
            | "vex"
            | "warden"
            | "breeze"
            | "creaking"
    )
}

fn projectile(kind: &str) -> bool {
    matches!(
        kind.trim_start_matches("minecraft:"),
        "arrow"
            | "spectral_arrow"
            | "trident"
            | "fireball"
            | "small_fireball"
            | "wind_charge"
            | "breeze_wind_charge"
            | "shulker_bullet"
            | "snowball"
            | "egg"
            | "potion"
    )
}

/// A player's reach for an attack.
const REACH: f64 = 3.0;

/// What a reflex does now when the model forces it, whatever its rules say: as a rule of it that fires.
/// None when it has nothing to act on (no hostile to fight, no projectile to dodge).
pub fn forced(
    act: Do,
    body: &Body,
    seen: &[crate::ai_vision::Sighting],
    target: Option<i32>,
) -> Option<Act> {
    let seen: Vec<_> = match target {
        Some(id) => seen.iter().filter(|s| s.id == id).cloned().collect(),
        None => seen.to_vec(),
    };
    // The target counts as hostile and incoming when the model names it.
    let when = match act {
        Do::Dodge => When::ArrowIncoming(f64::MAX),
        _ => When::HealthBelow(f64::MAX),
    };
    let rule = [Rule { when, act }];
    if target.is_some() && matches!(act, Do::Fight | Do::Retreat) {
        let mut named = seen.clone();
        for s in &mut named {
            s.kind = "minecraft:zombie".into();
        }
        return decide(&rule, body, &named).map(|(_, a)| a);
    }
    decide(&rule, body, &seen).map(|(_, a)| a)
}

/// The first rule that fires, and what it does now; None when no rule fires.
pub fn decide(
    rules: &[Rule],
    body: &Body,
    seen: &[crate::ai_vision::Sighting],
) -> Option<(usize, Act)> {
    let center = |s: &crate::ai_vision::Sighting| s.center;
    let flat = |p: [f64; 3]| {
        let (dx, dz) = (p[0] - body.feet[0], p[2] - body.feet[2]);
        ((dx * dx + dz * dz).sqrt(), dx, dz)
    };
    let nearest_hostile = seen
        .iter()
        .filter(|s| hostile(&s.kind))
        .min_by(|a, b| a.distance.total_cmp(&b.distance));
    let incoming = seen
        .iter()
        .filter(|s| projectile(&s.kind))
        .filter_map(|s| will_hit(s.center, s.velocity, body.lo, body.hi, 0.1, 40.0).map(|t| (s, t)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    for (i, rule) in rules.iter().enumerate() {
        let fires = match rule.when {
            When::HostileWithin(r) => nearest_hostile.is_some_and(|h| h.distance <= r),
            When::ArrowIncoming(ticks) => incoming.is_some_and(|(_, t)| t <= ticks),
            When::HealthBelow(h) => body.health < h,
            When::HungerBelow(f) => body.food < f,
            When::Burning => body.burning,
            When::Falling => !body.on_ground && body.velocity[1] < -0.5,
            When::InLava => body.in_lava,
        };
        if !fires {
            continue;
        }
        let act = match rule.act {
            Do::Fight => {
                let Some(h) = nearest_hostile else { continue };
                let (d, dx, dz) = flat(center(h));
                if h.distance > REACH {
                    // Close in.
                    Act::Step([dx / d.max(1e-9), dz / d.max(1e-9)])
                } else if !body.attack_ready {
                    Act::Wait
                } else if body.on_ground {
                    // A crit is a hit while falling: jump first.
                    Act::Jump
                } else if body.velocity[1] < 0.0 {
                    Act::Attack(h.id)
                } else {
                    Act::Wait
                }
            }
            Do::Retreat => {
                let Some(h) = nearest_hostile else { continue };
                let (d, dx, dz) = flat(center(h));
                // Caught up with (a zombie walks as fast as it does): a full hit knocks it back, room to
                // run; between hits it keeps running.
                if h.distance <= REACH && body.attack_ready {
                    Act::Attack(h.id)
                } else {
                    Act::Step([-dx / d.max(1e-9), -dz / d.max(1e-9)])
                }
            }
            Do::Dodge => {
                let Some((s, _)) = incoming else { continue };
                // Across its path: the side its line passes farther from.
                let v = s.velocity;
                let len = (v[0] * v[0] + v[2] * v[2]).sqrt().max(1e-9);
                let side = [-v[2] / len, v[0] / len];
                let (_, dx, dz) = flat(s.center);
                let toward = dx * side[0] + dz * side[1];
                if toward > 0.0 {
                    Act::Step([-side[0], -side[1]])
                } else {
                    Act::Step(side)
                }
            }
            Do::Block => Act::Block,
            Do::Eat => Act::Eat,
            Do::Drink => Act::Drink,
            Do::FleeToWater => {
                // Toward the water, into it: in its cell already, nothing more to do.
                let Some(w) = body.water else { continue };
                let (d, dx, dz) = flat(w);
                if d < 0.3 {
                    continue;
                }
                Act::Step([dx / d, dz / d])
            }
        };
        return Some((i, act));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_vision::{Noise, Seen, bundle, react};

    fn ground(_x: i32, y: i32, _z: i32) -> bool {
        y < 64
    }

    fn body() -> Body {
        Body {
            feet: [0.0, 64.0, 0.0],
            lo: [-0.3, 64.0, -0.3],
            hi: [0.3, 65.8, 0.3],
            velocity: [0.0; 3],
            on_ground: true,
            health: 20.0,
            food: 20.0,
            burning: false,
            in_lava: false,
            water: None,
            attack_ready: true,
        }
    }

    #[test]
    fn burning_it_heads_for_the_water_and_without_any_lets_the_next_rule_act() {
        let rules = parse_rules(&serde_json::json!([
            { "when": "burning", "do": "flee_to_water" },
            { "when": "burning", "do": "drink" },
        ]))
        .unwrap();
        let mut b = Body {
            burning: true,
            water: Some([4.5, 64.5, 0.5]),
            ..body()
        };
        b.feet = [0.5, 64.0, 0.5];
        assert_eq!(decide(&rules, &b, &[]), Some((0, Act::Step([1.0, 0.0]))));
        b.water = None;
        assert_eq!(decide(&rules, &b, &[]), Some((1, Act::Drink)));
    }

    fn sighting(
        id: i32,
        kind: &str,
        center: [f64; 3],
        velocity: [f64; 3],
    ) -> crate::ai_vision::Sighting {
        let d = (center[0].powi(2) + (center[1] - 65.0).powi(2) + center[2].powi(2)).sqrt();
        crate::ai_vision::Sighting {
            id,
            kind: kind.into(),
            distance: d,
            center,
            velocity,
            focused: false,
        }
    }

    #[test]
    fn the_model_forces_a_reflex_on_what_it_names() {
        let cow = [sighting(6, "minecraft:cow", [0.0, 65.0, 2.0], [0.0; 3])];
        // No rule would fight a cow; forced at it by id, it does.
        assert_eq!(forced(Do::Fight, &body(), &cow, Some(6)), Some(Act::Jump));
        assert_eq!(
            forced(Do::Fight, &body(), &cow, None),
            None,
            "nothing hostile, nothing named"
        );
        assert_eq!(forced(Do::Eat, &body(), &[], None), Some(Act::Eat));
        assert_eq!(
            forced(Do::Dodge, &body(), &[], None),
            None,
            "nothing coming"
        );
    }

    #[test]
    fn rules_are_read_and_checked() {
        let rules = parse_rules(&serde_json::json!([
            { "when": "arrow_incoming", "value": 10, "do": "dodge" },
            { "when": "hostile_within", "value": 6, "do": "fight" },
        ]))
        .unwrap();
        assert_eq!(
            rules[1],
            Rule {
                when: When::HostileWithin(6.0),
                act: Do::Fight
            }
        );
        assert!(
            parse_rules(&serde_json::json!([{ "when": "hostile_within", "do": "fight" }])).is_err()
        );
        assert!(parse_rules(&serde_json::json!([{ "when": "dancing", "do": "fight" }])).is_err());
        assert!(
            parse_rules(&serde_json::json!(vec![
                serde_json::json!({ "when": "burning", "do": "drink" });
                33
            ]))
            .is_err()
        );
    }

    #[test]
    fn retreating_it_runs_and_hits_back_only_what_caught_up_with_it() {
        let rules = parse_rules(
            &serde_json::json!([{ "when": "health_below", "value": 6, "do": "retreat" }]),
        )
        .unwrap();
        let weak = Body {
            health: 3.0,
            ..body()
        };
        let far = [sighting(1, "minecraft:zombie", [5.0, 65.0, 0.0], [0.0; 3])];
        assert_eq!(
            decide(&rules, &weak, &far),
            Some((0, Act::Step([-1.0, 0.0])))
        );
        let near = [sighting(1, "minecraft:zombie", [1.5, 65.0, 0.0], [0.0; 3])];
        assert_eq!(decide(&rules, &weak, &near), Some((0, Act::Attack(1))));
        // Its weapon not ready: it runs on.
        let tired = Body {
            attack_ready: false,
            ..weak
        };
        assert_eq!(
            decide(&rules, &tired, &near),
            Some((0, Act::Step([-1.0, 0.0])))
        );
    }

    #[test]
    fn it_fights_with_a_crit_jump_then_hit_as_it_falls() {
        let rules = [Rule {
            when: When::HostileWithin(6.0),
            act: Do::Fight,
        }];
        let zombie = [sighting(5, "minecraft:zombie", [0.0, 65.0, 2.0], [0.0; 3])];
        let mut b = body();
        assert_eq!(decide(&rules, &b, &zombie), Some((0, Act::Jump)));
        b.on_ground = false;
        b.velocity[1] = 0.3;
        assert_eq!(
            decide(&rules, &b, &zombie),
            Some((0, Act::Wait)),
            "still rising"
        );
        b.velocity[1] = -0.2;
        assert_eq!(
            decide(&rules, &b, &zombie),
            Some((0, Act::Attack(5))),
            "the crit"
        );
        b.attack_ready = false;
        assert_eq!(
            decide(&rules, &b, &zombie),
            Some((0, Act::Wait)),
            "the cooldown"
        );
        // Farther than reach: it closes in.
        let far = [sighting(5, "minecraft:zombie", [0.0, 65.0, 5.0], [0.0; 3])];
        assert_eq!(
            decide(&rules, &body(), &far),
            Some((0, Act::Step([0.0, 1.0])))
        );
        // A cow is no hostile.
        assert_eq!(
            decide(
                &rules,
                &body(),
                &[sighting(6, "minecraft:cow", [0.0, 65.0, 2.0], [0.0; 3])]
            ),
            None
        );
    }

    #[test]
    fn the_first_rule_that_fires_wins_and_a_dodge_steps_across() {
        let rules = [
            Rule {
                when: When::ArrowIncoming(10.0),
                act: Do::Dodge,
            },
            Rule {
                when: When::HostileWithin(6.0),
                act: Do::Fight,
            },
        ];
        // An arrow from +Z straight at it, a bit to its +X side: it steps to -X.
        let seen = [
            sighting(1, "minecraft:arrow", [0.1, 65.0, 15.0], [0.0, 0.0, -3.0]),
            sighting(5, "minecraft:zombie", [0.0, 65.0, 2.0], [0.0; 3]),
        ];
        let (rule, act) = decide(&rules, &body(), &seen).unwrap();
        assert_eq!(rule, 0);
        let Act::Step(dir) = act else {
            panic!("{act:?}")
        };
        assert!(dir[0] < -0.9, "{dir:?}");
        // Too far off (more than 10 ticks): the fight comes first.
        let later = [
            sighting(1, "minecraft:arrow", [0.1, 65.0, 39.0], [0.0, 0.0, -3.0]),
            sighting(5, "minecraft:zombie", [0.0, 65.0, 2.0], [0.0; 3]),
        ];
        assert_eq!(decide(&rules, &body(), &later).map(|r| r.0), Some(1));
    }

    #[test]
    fn an_arrow_straight_at_it_hits_in_its_time_and_one_beside_passes() {
        let body = ([-0.3, 64.0, -0.3], [0.3, 65.8, 0.3]);
        let ticks = will_hit(
            [0.0, 65.25, 20.0],
            [0.0, 0.0, -3.0],
            body.0,
            body.1,
            0.0,
            20.0,
        )
        .unwrap();
        assert!((ticks - 6.57).abs() < 0.05, "{ticks}");
        assert_eq!(
            will_hit(
                [5.0, 65.0, 20.0],
                [0.0, 0.0, -3.0],
                body.0,
                body.1,
                0.0,
                20.0
            ),
            None
        );
        assert_eq!(
            will_hit([0.0, 65.0, 20.0], [0.0; 3], body.0, body.1, 0.0, 20.0),
            None,
            "still"
        );
    }

    #[test]
    fn the_error_makes_a_far_dodge_misjudge_sometimes() {
        // An arrow at 30 blocks aimed at the AI's edge: with the error, some passes judge it a miss.
        let eye = [0.0, 65.62, 0.0];
        let arrow = Seen {
            id: 1,
            kind: "minecraft:arrow".into(),
            lo: [0.05, 65.0, 29.75],
            hi: [0.55, 65.5, 30.25],
            velocity: [0.0, 0.0, -3.0],
        };
        let rays = bundle(eye, [0.3, 65.25, 30.0], 2.0, 40.0);
        let (mut hits, mut misses) = (0, 0);
        let mut noise = Noise::new(11);
        for _ in 0..200 {
            let seen = react(
                eye,
                &rays,
                std::slice::from_ref(&arrow),
                &ground,
                1.0,
                &mut noise,
            );
            let s = &seen[0];
            match will_hit(
                s.center,
                s.velocity,
                [-0.3, 64.0, -0.3],
                [0.3, 65.8, 0.3],
                0.0,
                20.0,
            ) {
                Some(_) => hits += 1,
                None => misses += 1,
            }
        }
        assert!(hits > 0 && misses > 0, "hits {hits}, misses {misses}");
    }
}
