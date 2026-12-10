//! The server's AI player (`GuestKind::Ai`) is a player to everyone else, unlike a mod's fake: it joins
//! the others' Tab lists, and its skin and name change on the fly, sent again as SkinsRestorer's refresh.
use super::pending_move_tests::with_input_context;
use super::*;
use horizon_protocol::packets::login::Property;

/// The uuids and names the PlayerInfoUpdates Bob was sent list.
fn listed(rx: &std::sync::mpsc::Receiver<crate::lan::Out>) -> Vec<(u128, String)> {
    let mut out = Vec::new();
    while let Ok(crate::lan::Out::Packet(body)) = rx.try_recv() {
        let mut reader = horizon_protocol::buf::Reader::new(&body);
        let Ok(id) = reader.varint() else { continue };
        if let Ok(C::PlayerInfoUpdate(update)) = C::decode(id, reader.rest()) {
            out.extend(
                update
                    .entries
                    .iter()
                    .map(|e| (e.uuid, e.name.clone().unwrap_or_default())),
            );
        }
    }
    out
}

/// The AI player joined, as the game does on the `Joined` event it gets: placed.
fn join(hub: &mut Hub, uuid: u128, name: &str, properties: Vec<Property>) -> u32 {
    assert!(hub.ai_join(uuid, name.into(), properties));
    let mut events = Vec::new();
    with_input_context(|ctx| hub.apply_ai_changes(ctx, &mut events));
    let [HostEvent::Joined(conn)] = events.as_slice() else {
        panic!("one join");
    };
    let conn = *conn;
    with_input_context(|ctx| hub.place_new_player(conn, ctx));
    conn
}

#[test]
fn the_ai_player_joins_the_tab_list_as_a_player() {
    let (mut hub, bob_rx) = hub_with_a_guest();
    while bob_rx.try_recv().is_ok() {}
    join(&mut hub, 77, "Claude", Vec::new());
    assert!(listed(&bob_rx).contains(&(77, "Claude".to_owned())));
    assert_eq!(hub.online_count(), 2);
    let ai = hub.guests.iter().find(|g| g.uuid == 77).unwrap();
    assert!(ai.is_ai() && !ai.is_fake() && ai.loaded && ai.acts_without_connection());
    // One AI of a uuid or a name.
    assert!(!hub.ai_join(77, "Other".into(), Vec::new()));
    assert!(!hub.ai_join(78, "claude".into(), Vec::new()));
}

#[test]
fn a_fake_stays_out_of_the_tab_list() {
    let (mut hub, bob_rx) = hub_with_a_guest();
    join(&mut hub, 77, "Claude", Vec::new());
    let i = hub.guests.iter().position(|g| g.uuid == 77).unwrap();
    hub.guests.update(i, |g| {
        g.kind = crate::lan::guest::GuestKind::Fake;
        g.placed = false;
    });
    while bob_rx.try_recv().is_ok() {}
    let conn = hub.guests[i].conn;
    with_input_context(|ctx| hub.place_new_player(conn, ctx));
    assert!(!listed(&bob_rx).iter().any(|(uuid, _)| *uuid == 77));
    assert_eq!(hub.online_count(), 1);
}

#[test]
fn the_ai_players_skin_and_name_change_on_the_fly_and_it_leaves() {
    let (mut hub, _bob_rx) = hub_with_a_guest();
    join(&mut hub, 77, "Claude", Vec::new());
    let skin = Property {
        name: "textures".into(),
        value: "e30=".into(),
        signature: Some("c2ln".into()),
    };
    assert!(hub.set_ai_profile(77, Some("Neo".into()), Some(vec![skin.clone()])));
    let g = hub.guests.iter().find(|g| g.uuid == 77).unwrap();
    assert_eq!((g.name.as_str(), &g.properties), ("Neo", &vec![skin]));
    assert_eq!(
        hub.tracker_hidden(77),
        Some(u8::MAX),
        "sent again to the others"
    );
    assert!(!hub.set_ai_profile(77, Some("bad name!".into()), None));
    assert!(
        !hub.set_ai_profile(1, Some("Bob2".into()), None),
        "Bob is no AI"
    );
    assert!(hub.ai_leave(77));
    let mut events = Vec::new();
    with_input_context(|ctx| hub.apply_ai_changes(ctx, &mut events));
    assert!(matches!(events.as_slice(), [HostEvent::Left(g)] if g.uuid == 77));
    assert!(!hub.guests.iter().any(|g| g.uuid == 77));
    assert!(!hub.ai_leave(77));
}

#[test]
fn the_ai_player_walks_a_step_a_tick() {
    let (mut hub, _bob_rx) = hub_with_a_guest();
    join(&mut hub, 77, "Claude", Vec::new());
    let start = hub.guests.iter().find(|g| g.uuid == 77).unwrap().position;
    let mut events = Vec::new();
    for k in 1..=10 {
        let to = [start[0] + 0.2 * f64::from(k), start[1], start[2]];
        assert!(hub.ai_move(77, to, (0.0, 0.0), true));
        with_input_context(|ctx| hub.apply_ai_changes(ctx, &mut events));
        let at = hub.guests.iter().find(|g| g.uuid == 77).unwrap().position;
        eprintln!("tick {k}: at {at:?}, {} events", events.len());
    }
    let at = hub.guests.iter().find(|g| g.uuid == 77).unwrap().position;
    assert!(
        (at[0] - (start[0] + 2.0)).abs() < 1e-6,
        "walked from {start:?} to {at:?}"
    );
}
