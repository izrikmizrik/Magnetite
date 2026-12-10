//! The AI player's skin, as a player's: one of the game's 18 default skins (9 people, slim or wide arms), or
//! a skin it takes from a Mojang or Ely.by player by name, as SkinsRestorer's `/skin set` does.
//!
//! - A default skin needs nothing sent: every client picks it from the player's UUID
//!   (`DefaultPlayerSkin.get`), so the AI player gets a UUID that falls on the one it chose.
//! - A Mojang player's skin is their profile's `textures` property, signed by Mojang: every client shows it,
//!   vanilla ones too.
//! - An Ely.by player's skin is signed by Ely.by: Magnetite clients show it (Ely.by's texture hosts are
//!   allowed beside Mojang's); a vanilla client without authlib-injector shows the default skin instead.
//!
//! A PNG of its own would need a signing service (MineSkin) to upload it: not done here. Any of them changes
//! on the fly (`profile_request`): the game sends the AI player to everyone again, as SkinsRestorer does.

use serde_json::{Value, json};

/// The game's default skins, in `DefaultPlayerSkin`'s order: the first nine slim, the next nine wide.
pub const PEOPLE: [&str; 9] = [
    "alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri",
];

/// The default skin a UUID shows, as clients pick it: (person, slim).
pub fn default_skin(uuid: u128) -> (&'static str, bool) {
    let hilo = ((uuid >> 64) as u64) ^ (uuid as u64);
    let hash = ((hilo >> 32) as i32) ^ (hilo as i32);
    let i = hash.rem_euclid(18) as usize;
    (PEOPLE[i % 9], i < 9)
}

/// A version-4 UUID (random, as an offline server's are not; a player's own is never taken) from `seed` that
/// shows `person`'s default skin with slim or wide arms. None for a person the game doesn't have.
pub fn uuid_for(person: &str, slim: bool, seed: u64) -> Option<u128> {
    PEOPLE.iter().position(|p| *p == person)?;
    let mut state = seed | 1;
    loop {
        // xorshift: the same seed always gives the same UUID, so a restart keeps the AI player who it was.
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let raw = (u128::from(next()) << 64) | u128::from(next());
        // Version 4, variant 2: the bits a UUID's kind sits in.
        let uuid = (raw & !(0xF << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
        if default_skin(uuid) == (PEOPLE.iter().copied().find(|p| *p == person)?, slim) {
            return Some(uuid);
        }
    }
}

/// Where the AI player's skin comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Default { person: String, slim: bool },
    Mojang(String),
    Ely(String),
}

/// A skin request from the AI's tool call: `{"default": "alex", "slim": true}`, `{"mojang": "Name"}` or
/// `{"ely": "Name"}`.
pub fn source(input: &Value) -> Result<Source, String> {
    let name = |key: &str| -> Option<Result<String, String>> {
        input[key].as_str().map(|n| {
            let n = n.trim();
            if (3..=16).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                Ok(n.to_owned())
            } else {
                Err(format!("{n:?} isn't a player name"))
            }
        })
    };
    if let Some(person) = input["default"].as_str() {
        let person = person.trim().to_ascii_lowercase();
        if !PEOPLE.contains(&person.as_str()) {
            return Err(format!("the default skins are {}", PEOPLE.join(", ")));
        }
        return Ok(Source::Default {
            person,
            slim: input["slim"].as_bool().unwrap_or(false),
        });
    }
    if let Some(n) = name("mojang") {
        return n.map(Source::Mojang);
    }
    if let Some(n) = name("ely") {
        return n.map(Source::Ely);
    }
    Err(
        "a skin is {\"default\": person, \"slim\": bool}, {\"mojang\": name} or {\"ely\": name}"
            .into(),
    )
}

/// The URLs a named skin is read from: the profile lookup (Mojang only) and the signed textures.
pub fn lookup_urls(source: &Source) -> Option<(Option<String>, String)> {
    match source {
        Source::Default { .. } => None,
        Source::Mojang(name) => Some((
            Some(format!(
                "https://api.mojang.com/users/profiles/minecraft/{name}"
            )),
            "https://sessionserver.mojang.com/session/minecraft/profile/{id}?unsigned=false".into(),
        )),
        // Ely.by's skin system signs a player's textures by name.
        Source::Ely(name) => Some((
            None,
            format!("https://skinsystem.ely.by/textures/signed/{name}?proxy=true"),
        )),
    }
}

/// The signed `textures` property in a profile answer (Mojang's session server or Ely.by's skin system), as
/// the game sets it: `{"name": "textures", "value", "signature"}`.
pub fn textures(profile: &Value) -> Result<Value, String> {
    let property = profile["properties"]
        .as_array()
        .and_then(|list| list.iter().find(|p| p["name"] == "textures"))
        .ok_or("that player has no skin")?;
    let value = property["value"].as_str().ok_or("no textures value")?;
    let signature = property["signature"]
        .as_str()
        .ok_or("the textures aren't signed")?;
    Ok(json!({ "name": "textures", "value": value, "signature": signature }))
}

/// The profile properties for `source`: none for a default skin (the uuid picks it), else the player's
/// signed textures, read from Mojang or Ely.by.
pub fn fetch(source: &Source) -> Result<Vec<Value>, String> {
    let Some((lookup, textures_url)) = lookup_urls(source) else {
        return Ok(Vec::new());
    };
    let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(15)).build();
    let get = |url: &str| -> Result<Value, String> {
        match agent.get(url).call() {
            Ok(r) => r
                .into_string()
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str(&s).map_err(|e| format!("not JSON: {e}"))),
            Err(ureq::Error::Status(404 | 204, _)) => Err("no player of that name".into()),
            Err(ureq::Error::Status(code, _)) => Err(format!("{url} answered {code}")),
            Err(e) => Err(format!("couldn't reach {url}: {e}")),
        }
    };
    let url = match lookup {
        Some(lookup) => {
            let id = get(&lookup)?["id"].as_str().ok_or("no player of that name")?.to_owned();
            textures_url.replace("{id}", &id)
        }
        None => textures_url,
    };
    Ok(vec![textures(&get(&url)?)?])
}

/// The game's `ai-join` request: the AI player of `uuid` joins as `name` with `properties`.
pub fn join_request(uuid: u128, name: &str, properties: &[Value]) -> String {
    format!("ai-join {}", json!({ "uuid": format!("{uuid:032x}"), "name": name, "properties": properties }))
}

/// The game's `ai-profile` request: a new skin, a new name, or both, on the fly.
pub fn profile_request(uuid: u128, name: Option<&str>, properties: Option<&[Value]>) -> String {
    let mut v = json!({ "uuid": format!("{uuid:032x}") });
    if let Some(name) = name {
        v["name"] = json!(name);
    }
    if let Some(properties) = properties {
        v["properties"] = json!(properties);
    }
    format!("ai-profile {v}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uuid_falls_on_the_default_skin_asked_for() {
        for (i, person) in PEOPLE.iter().enumerate() {
            for slim in [false, true] {
                let uuid = uuid_for(person, slim, 0x5EED + i as u64).unwrap();
                assert_eq!(default_skin(uuid), (*person, slim));
                assert_eq!((uuid >> 76) & 0xF, 4, "version 4");
                assert_eq!(
                    uuid_for(person, slim, 0x5EED + i as u64),
                    Some(uuid),
                    "the same seed, the same UUID"
                );
            }
        }
        assert_eq!(uuid_for("herobrine", false, 1), None);
    }

    #[test]
    fn the_client_table_agrees() {
        // DefaultPlayerSkin's table in the client (tab_list.rs), for a few UUIDs.
        for uuid in [
            1u128,
            0xDEAD_BEEF,
            u128::MAX / 3,
            0x1234_5678_9ABC_DEF0_0FED_CBA9_8765_4321,
        ] {
            let (person, slim) = default_skin(uuid);
            let hilo = ((uuid >> 64) as u64) ^ (uuid as u64);
            let i = (((hilo >> 32) as i32) ^ (hilo as i32)).rem_euclid(18) as usize;
            assert_eq!(i < 9, slim);
            assert_eq!(PEOPLE[i % 9], person);
        }
    }

    #[test]
    fn skins_are_asked_for_by_name() {
        assert_eq!(
            source(&json!({ "default": "Steve", "slim": true })),
            Ok(Source::Default {
                person: "steve".into(),
                slim: true
            })
        );
        assert_eq!(
            source(&json!({ "mojang": "Notch" })),
            Ok(Source::Mojang("Notch".into()))
        );
        assert_eq!(
            source(&json!({ "ely": "erickskrauch" })),
            Ok(Source::Ely("erickskrauch".into()))
        );
        assert!(source(&json!({ "mojang": "../x" })).is_err());
        assert!(source(&json!({ "default": "herobrine" })).is_err());
        assert!(source(&json!({})).is_err());
        assert!(
            lookup_urls(&Source::Ely("a_b".into()))
                .unwrap()
                .1
                .contains("skinsystem.ely.by/textures/signed/a_b")
        );
    }

    #[test]
    fn requests_carry_the_uuid_as_32_hex_digits() {
        let join = join_request(0xAB, "Claude", &[]);
        assert!(join.starts_with("ai-join {"));
        let v: Value = serde_json::from_str(&join["ai-join ".len()..]).unwrap();
        assert_eq!(v["uuid"], "000000000000000000000000000000ab");
        let profile = profile_request(0xAB, None, Some(&[json!({ "name": "textures", "value": "e30=" })]));
        let v: Value = serde_json::from_str(&profile["ai-profile ".len()..]).unwrap();
        assert!(v.get("name").is_none() && v["properties"][0]["name"] == "textures");
        // A default skin needs nothing fetched.
        assert_eq!(fetch(&Source::Default { person: "kai".into(), slim: true }), Ok(Vec::new()));
    }

    #[test]
    fn only_signed_textures_are_taken() {
        let signed =
            json!({ "properties": [{ "name": "textures", "value": "e30=", "signature": "c2ln" }] });
        assert_eq!(textures(&signed).unwrap()["signature"], "c2ln");
        let unsigned = json!({ "properties": [{ "name": "textures", "value": "e30=" }] });
        assert!(textures(&unsigned).is_err());
        assert!(textures(&json!({ "properties": [] })).is_err());
    }
}
