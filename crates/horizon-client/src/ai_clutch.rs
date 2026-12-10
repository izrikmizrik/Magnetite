//! The AI player's fall and movement reflexes (`ai_reflex` runs them): what saves a fall, and when to use it,
//! from its fall speed and the ground its sight rays see below.
//!
//! - *Clutches*: a water bucket placed on the ground just before it lands (and taken back), a wind charge
//!   fired at the ground under it (its burst cancels the fall: vanilla resets the fall distance of what it
//!   launches), a cobweb, hay or slime block, a boat; and an ender pearl thrown at safe ground.
//! - *Wind charge jump*: a charge at its feet to go high, and with a mace the *smash*: up with a charge, down
//!   on the target, the hit as it falls.
//!
//! Vanilla's numbers: gravity 0.08 a tick, drag 0.98; fall damage is the fall distance less 3 (the safe
//! fall), half a heart a block; water, cobwebs, hay (a fifth), slime (bounce) and boats change it.

/// A player's gravity and drag a tick.
const GRAVITY: f64 = 0.08;
const DRAG: f64 = 0.98;
/// Blocks a player falls without damage.
pub const SAFE_FALL: f64 = 3.0;
/// How high its feet may be over the ground for its hand to reach it: a player's block reach (4.5) from its
/// eye (1.62 over its feet).
const REACH: f64 = 4.5 - 1.62;

/// The damage of a fall of `distance` blocks on plain ground (no armour, no effects).
pub fn fall_damage(distance: f64) -> f64 {
    (distance - SAFE_FALL).ceil().max(0.0)
}

/// Ticks until a body at `height` above the ground, moving `vy` blocks a tick (negative is down), lands;
/// None when it doesn't within 200 ticks.
pub fn ticks_to_land(height: f64, mut vy: f64) -> Option<u32> {
    let mut y = height;
    for t in 1..=200 {
        y += vy;
        if y <= 0.0 {
            return Some(t);
        }
        vy = (vy - GRAVITY) * DRAG;
    }
    None
}

/// What it has to save a fall with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kit {
    pub water_bucket: bool,
    pub wind_charge: bool,
    pub cobweb: bool,
    pub hay: bool,
    pub slime: bool,
    pub boat: bool,
    pub ender_pearl: bool,
    pub mace: bool,
}

/// What the ground under it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ground {
    /// A block water can be placed on.
    Solid,
    /// Already water: nothing to do.
    Water,
    /// Lava, or nothing seen within its rays.
    Lava,
    Unseen,
}

/// What saves this fall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clutch {
    /// Nothing to do yet: wait so many ticks.
    Wait(u32),
    WaterBucket,
    /// Fire a wind charge at the ground under it.
    WindCharge,
    PlaceCobweb,
    PlaceHay,
    PlaceSlime,
    PlaceBoat,
    /// Throw a pearl at safe ground (the caller picks where its rays saw).
    EnderPearl,
    /// Nothing saves it (or the fall is safe).
    None,
}

/// The clutch for a fall: `fallen` so far, `height` above the ground below, `vy` now, on `ground`, with
/// `kit`. Water first (no loss, it takes it back), then a wind charge, then blocks; the moment is the last
/// tick its reach allows, as a player's is.
pub fn clutch(fallen: f64, height: f64, vy: f64, ground: Ground, kit: Kit) -> Clutch {
    let total = fallen + height;
    if fall_damage(total) <= 0.0 || ground == Ground::Water {
        return Clutch::None;
    }
    let Some(land) = ticks_to_land(height, vy) else {
        return Clutch::None;
    };
    if ground == Ground::Lava || ground == Ground::Unseen {
        return if kit.ender_pearl {
            Clutch::EnderPearl
        } else {
            Clutch::None
        };
    }
    // Within reach of the ground: place now, or wait for the tick it comes within reach.
    let within = height <= REACH;
    let wait_for_reach = || {
        let mut y = height;
        let mut v = vy;
        let mut t = 0;
        while y > REACH && t < 200 {
            y += v;
            v = (v - GRAVITY) * DRAG;
            t += 1;
        }
        t
    };
    let place = |what: Clutch| {
        if within {
            what
        } else {
            Clutch::Wait(wait_for_reach())
        }
    };
    if kit.water_bucket {
        return place(Clutch::WaterBucket);
    }
    if kit.wind_charge {
        // The charge flies 1.5 blocks a tick: fire it two ticks before landing, so it bursts under the feet.
        return if land <= 2 {
            Clutch::WindCharge
        } else {
            Clutch::Wait(land - 2)
        };
    }
    for (has, what) in [
        (kit.cobweb, Clutch::PlaceCobweb),
        (kit.slime, Clutch::PlaceSlime),
        (kit.boat, Clutch::PlaceBoat),
        (kit.hay, Clutch::PlaceHay),
    ] {
        if has {
            return place(what);
        }
    }
    if kit.ender_pearl {
        Clutch::EnderPearl
    } else {
        Clutch::None
    }
}

/// Damage of the fall a clutch leaves: none for water, a cobweb, a slime block, a boat or a wind charge;
/// a fifth on hay.
pub fn damage_after(clutch: Clutch, distance: f64) -> f64 {
    match clutch {
        Clutch::PlaceHay => (fall_damage(distance) * 0.2).floor(),
        Clutch::None | Clutch::Wait(_) => fall_damage(distance),
        Clutch::EnderPearl => 5.0,
        _ => 0.0,
    }
}

/// A mace's smash: its damage on a hit after falling `distance` (vanilla: 4 a block for the first 3,
/// 2 a block for the next 5, 1 a block after), over the mace's own 5 (6 with the hit's base).
pub fn mace_bonus(distance: f64) -> f64 {
    if distance <= 1.5 {
        return 0.0;
    }
    let first = distance.min(3.0);
    let second = (distance - 3.0).clamp(0.0, 5.0);
    let rest = (distance - 8.0).max(0.0);
    4.0 * first + 2.0 * second + rest
}

/// The steps of a wind charge smash on a target `distance` away (horizontal): a charge at its feet (up
/// about 7 blocks), toward the target while it rises, the hit as it falls on it; None out of a charge's
/// carry.
pub fn smash_plan(distance: f64) -> Option<[&'static str; 4]> {
    (distance <= 6.0).then_some([
        "wind_charge_at_feet",
        "move_toward_target",
        "wait_for_fall",
        "attack_with_mace",
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_hurt_past_three_blocks() {
        assert_eq!(fall_damage(3.0), 0.0);
        assert_eq!(fall_damage(4.0), 1.0);
        assert_eq!(fall_damage(23.0), 20.0, "a full health bar");
        // From rest, 20 blocks takes about 2 seconds.
        let t = ticks_to_land(20.0, 0.0).unwrap();
        assert!((20..=26).contains(&t), "{t}");
    }

    #[test]
    fn water_first_placed_once_the_ground_is_in_reach() {
        let kit = Kit {
            water_bucket: true,
            wind_charge: true,
            ..Kit::default()
        };
        assert_eq!(
            clutch(10.0, 20.0, -1.0, Ground::Solid, kit),
            Clutch::Wait(13),
            "wait till in reach"
        );
        assert_eq!(
            clutch(26.0, 2.5, -2.0, Ground::Solid, kit),
            Clutch::WaterBucket
        );
        assert_eq!(
            clutch(0.0, 2.0, -0.5, Ground::Solid, kit),
            Clutch::None,
            "a safe fall"
        );
        assert_eq!(
            clutch(20.0, 4.0, -2.0, Ground::Water, kit),
            Clutch::None,
            "water below already"
        );
    }

    #[test]
    fn a_wind_charge_saves_it_two_ticks_before_landing() {
        let kit = Kit {
            wind_charge: true,
            ..Kit::default()
        };
        let land = ticks_to_land(30.0, -0.5).unwrap();
        assert_eq!(
            clutch(5.0, 30.0, -0.5, Ground::Solid, kit),
            Clutch::Wait(land - 2)
        );
        assert_eq!(
            clutch(30.0, 3.0, -2.5, Ground::Solid, kit),
            Clutch::WindCharge
        );
        assert_eq!(damage_after(Clutch::WindCharge, 40.0), 0.0);
    }

    #[test]
    fn blocks_and_pearls_when_there_is_no_water() {
        let hay = Kit {
            hay: true,
            ..Kit::default()
        };
        assert_eq!(
            clutch(30.0, 2.5, -2.0, Ground::Solid, hay),
            Clutch::PlaceHay
        );
        assert_eq!(damage_after(Clutch::PlaceHay, 33.0), 6.0, "a fifth");
        let pearl = Kit {
            ender_pearl: true,
            ..Kit::default()
        };
        assert_eq!(
            clutch(30.0, 10.0, -2.0, Ground::Lava, pearl),
            Clutch::EnderPearl
        );
        assert_eq!(
            clutch(30.0, 10.0, -2.0, Ground::Lava, Kit::default()),
            Clutch::None
        );
    }

    #[test]
    fn a_mace_hits_harder_the_farther_it_falls() {
        assert_eq!(mace_bonus(1.0), 0.0);
        assert_eq!(mace_bonus(3.0), 12.0);
        assert_eq!(mace_bonus(8.0), 22.0);
        assert_eq!(mace_bonus(10.0), 24.0);
        assert!(smash_plan(4.0).is_some() && smash_plan(12.0).is_none());
    }
}
