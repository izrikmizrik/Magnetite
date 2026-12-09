//! `build JSON` on the control endpoint: the game MCP's builder (`horizon_client::builder`, the same JSON as
//! `horizon-ctl build`) for a dedicated server, so an agent builds through `POST /api/v1/build` or the
//! server's MCP without a player in the world. The shapes become vanilla `fill` and `setblock` commands run as
//! the console, in the overworld: a box is one command, not a block each, and a chunk that isn't loaded
//! answers as vanilla does.
//!
//! What the game's own `build` has and this doesn't: the ground under roads and terraforming (no surface is
//! read here), turning stairs and doors with a rotated build (a rotated build of blocks with properties is
//! refused), undo, and survival's item checks (the console builds as an operator).

use super::{Game, ServerState, capture_log};
use horizon_client::builder::{
    self, BuildRequest, FilterMode, MAX_BUILD_BLOCKS, MirrorMode, compress_to_commands,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Builds the commands of a request: none run.
pub(super) fn plan(request: &BuildRequest) -> Result<Vec<String>, String> {
    let rotated =
        builder::normalize_rotation(request.rotation)? != 0 || request.mirror != MirrorMode::None;
    let intents = builder::rasterize(request, &|_, _| None, MAX_BUILD_BLOCKS)?;
    // One map per filter: each gets its own mode on the vanilla command.
    let mut groups: BTreeMap<(u8, String), BTreeMap<[i32; 3], String>> = BTreeMap::new();
    for (pos, intent) in intents {
        if rotated && intent.block.contains('[') {
            return Err(
                "a rotated or mirrored build of blocks with properties needs the game's build (horizon-ctl build)"
                    .into(),
            );
        }
        let key = match intent.filter {
            FilterMode::All => (0, String::new()),
            FilterMode::Keep => (1, String::new()),
            FilterMode::Replace => (2, intent.replace.clone().unwrap_or_default()),
        };
        groups.entry(key).or_default().insert(pos, intent.block);
    }
    let mut commands = Vec::new();
    for ((mode, replace), voxels) in groups {
        for command in compress_to_commands(&voxels) {
            let command = command.trim_start_matches('/').to_owned();
            commands.push(match mode {
                0 => command,
                1 => format!("{command} keep"),
                _ => {
                    // `setblock` has no filter: a single block is a fill of one.
                    let fill = match command.strip_prefix("setblock ") {
                        Some(rest) => {
                            let w: Vec<&str> = rest.splitn(4, ' ').collect();
                            if w.len() < 4 {
                                return Err(format!("unexpected command {command}"));
                            }
                            format!("fill {0} {1} {2} {0} {1} {2} {3}", w[0], w[1], w[2], w[3])
                        }
                        None => command,
                    };
                    if replace.is_empty() {
                        fill
                    } else {
                        format!("{fill} replace {replace}")
                    }
                }
            });
        }
    }
    Ok(commands)
}

impl Game<'_> {
    /// `build JSON`: plans the request and, unless it's a dry run, runs its commands as the console.
    pub(super) fn build(&mut self, state: &mut ServerState, text: &str) -> Value {
        let request: BuildRequest = match serde_json::from_str(text.trim()) {
            Ok(r) => r,
            Err(e) => return json!({ "error": format!("invalid build JSON: {e}") }),
        };
        let commands = match plan(&request) {
            Ok(c) => c,
            Err(e) => return json!({ "error": e }),
        };
        if request.dry_run {
            return json!({ "ok": true, "dry_run": true, "commands": commands.len(), "first": commands.iter().take(20).collect::<Vec<_>>() });
        }
        let mut output = Vec::new();
        for command in &commands {
            output.extend(capture_log(|| self.console_command(state, command)));
        }
        // Vanilla's own lines: "Successfully filled 120 block(s)", "Could not set the block"...
        let failed = output
            .iter()
            .filter(|l| {
                let l = l.to_ascii_lowercase();
                l.contains("could not")
                    || l.contains("not loaded")
                    || l.contains("unknown")
                    || l.contains("invalid")
            })
            .count();
        json!({
            "ok": failed == 0,
            "commands": commands.len(),
            "failed": failed,
            "output": output.into_iter().take(40).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(json: Value) -> BuildRequest {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_box_is_one_fill_and_filters_become_vanilla_modes() {
        let r = request(json!({
            "origin": [0, 64, 0],
            "ops": [{ "op": "box", "from": [0, 0, 0], "to": [3, 0, 3], "block": "stone" }]
        }));
        let commands = plan(&r).unwrap();
        assert_eq!(commands.len(), 1, "{commands:?}");
        assert!(
            commands[0].starts_with("fill 0 64 0 3 64 3 "),
            "{commands:?}"
        );
        let keep = request(json!({
            "ops": [{ "op": "box", "from": [0, 64, 0], "to": [0, 64, 0], "block": "stone", "filter": "keep" }]
        }));
        let commands = plan(&keep).unwrap();
        assert!(
            commands[0].starts_with("setblock 0 64 0 ") && commands[0].ends_with(" keep"),
            "{commands:?}"
        );
    }

    #[test]
    fn a_rotated_build_of_stairs_is_refused() {
        let r = request(json!({
            "rotation": 90,
            "ops": [{ "op": "set", "pos": [0, 64, 0], "block": "oak_stairs[facing=east]" }]
        }));
        assert!(plan(&r).is_err());
    }
}
