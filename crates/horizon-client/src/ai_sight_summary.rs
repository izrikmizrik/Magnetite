//! What the AI player's model hears of its sight each turn: a few lines, not thousands of rays. Entities
//! by kind, how far and which way (ahead, behind, left, right, above, below, from its yaw); what is coming at
//! it; the ground ahead (a drop, a wall, water, lava); and the ores in view.

use crate::ai_vision::Sighting;

/// Which way `at` is from `eye` for a body looking at `yaw` (vanilla's degrees): "ahead", "ahead-left"...
pub fn bearing(eye: [f64; 3], yaw: f64, at: [f64; 3]) -> &'static str {
    let (dx, dz) = (at[0] - eye[0], at[2] - eye[2]);
    // The world angle of the target in the same measure as yaw (0 = +Z, 90 = -X).
    let to = (-dx).atan2(dz).to_degrees();
    let mut rel = to - yaw;
    while rel > 180.0 {
        rel -= 360.0;
    }
    while rel <= -180.0 {
        rel += 360.0;
    }
    // Positive rel turns toward -X from +Z: for a body facing +Z, -X is its right... vanilla's yaw grows
    // turning right (clockwise seen from above), so a positive rel is to the right.
    match rel {
        r if r.abs() <= 22.5 => "ahead",
        r if r.abs() >= 157.5 => "behind",
        r if (22.5..67.5).contains(&r) => "ahead-right",
        r if (67.5..112.5).contains(&r) => "right",
        r if r > 0.0 => "behind-right",
        r if (-67.5..-22.5).contains(&r) => "ahead-left",
        r if (-112.5..-67.5).contains(&r) => "left",
        _ => "behind-left",
    }
}

fn short(kind: &str) -> String {
    kind.trim_start_matches("minecraft:").replace('_', " ")
}

/// The lines of what it sees: nearest first, at most `max` entities, a projectile coming at it first of all.
pub fn summary(
    eye: [f64; 3],
    yaw: f64,
    seen: &[Sighting],
    incoming: &[(i32, f64)],
    max: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    for (id, ticks) in incoming {
        if let Some(s) = seen.iter().find(|s| s.id == *id) {
            out.push(format!(
                "{} coming at you from {}, hits in about {:.1} s",
                short(&s.kind),
                bearing(eye, yaw, s.center),
                ticks / 20.0
            ));
        }
    }
    let mut rest: Vec<&Sighting> = seen
        .iter()
        .filter(|s| !incoming.iter().any(|(id, _)| *id == s.id))
        .collect();
    rest.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    for s in rest.iter().take(max) {
        let dy = s.center[1] - eye[1];
        let height = if dy > 2.0 {
            ", above you"
        } else if dy < -3.0 {
            ", below you"
        } else {
            ""
        };
        out.push(format!(
            "{} (id {}) {:.0} blocks {}{height}",
            short(&s.kind),
            s.id,
            s.distance,
            bearing(eye, yaw, s.center)
        ));
    }
    if rest.len() > max {
        out.push(format!("and {} more", rest.len() - max));
    }
    out
}

/// What is ahead underfoot, from the sight rays: the drop to the ground a few blocks ahead (None: nothing
/// within reach of its rays), and whether it is water or lava.
pub fn ground_ahead(drop: Option<f64>, liquid: Option<&str>) -> Option<String> {
    match (drop, liquid) {
        (_, Some(l)) if l.contains("lava") => Some("lava ahead".into()),
        (Some(d), Some(_)) if d > 3.0 => Some(format!("a drop of {d:.0} blocks into water ahead")),
        (Some(d), None) if d > 3.0 => Some(format!("a drop of {d:.0} blocks ahead")),
        (None, _) => Some("no ground ahead as far as you see".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: i32, kind: &str, center: [f64; 3], distance: f64) -> Sighting {
        Sighting {
            id,
            kind: kind.into(),
            distance,
            center,
            velocity: [0.0; 3],
            focused: false,
        }
    }

    #[test]
    fn bearings_follow_its_yaw() {
        let eye = [0.0, 65.0, 0.0];
        // Facing +Z (yaw 0): +Z ahead, -Z behind, -X right (yaw 90 faces -X, a right turn), +X left.
        assert_eq!(bearing(eye, 0.0, [0.0, 65.0, 5.0]), "ahead");
        assert_eq!(bearing(eye, 0.0, [0.0, 65.0, -5.0]), "behind");
        assert_eq!(bearing(eye, 0.0, [-5.0, 65.0, 0.0]), "right");
        assert_eq!(bearing(eye, 0.0, [5.0, 65.0, 0.0]), "left");
        assert_eq!(bearing(eye, 0.0, [-5.0, 65.0, 5.0]), "ahead-right");
        // Turned to face -X, -X is ahead.
        assert_eq!(bearing(eye, 90.0, [-5.0, 65.0, 0.0]), "ahead");
    }

    #[test]
    fn the_model_hears_the_threat_first_then_the_nearest() {
        let eye = [0.0, 65.0, 0.0];
        let seen = [
            at(1, "minecraft:zombie", [0.0, 65.0, 6.0], 6.0),
            at(2, "minecraft:arrow", [0.0, 65.0, -12.0], 12.0),
            at(3, "minecraft:cow", [3.0, 65.0, 0.0], 3.0),
            at(4, "minecraft:bat", [0.0, 70.0, 2.0], 5.0),
        ];
        let lines = summary(eye, 0.0, &seen, &[(2, 8.0)], 2);
        assert_eq!(
            lines[0],
            "arrow coming at you from behind, hits in about 0.4 s"
        );
        assert_eq!(lines[1], "cow (id 3) 3 blocks left");
        assert_eq!(lines[2], "bat (id 4) 5 blocks ahead, above you");
        assert_eq!(lines[3], "and 1 more");
    }

    #[test]
    fn the_ground_ahead_in_words() {
        assert_eq!(
            ground_ahead(Some(1.0), None),
            None,
            "a step is nothing to say"
        );
        assert_eq!(
            ground_ahead(Some(12.0), None).unwrap(),
            "a drop of 12 blocks ahead"
        );
        assert_eq!(
            ground_ahead(Some(1.0), Some("minecraft:lava")).unwrap(),
            "lava ahead"
        );
        assert!(ground_ahead(None, None).is_some());
    }
}
