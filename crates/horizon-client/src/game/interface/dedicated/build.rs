//! `build JSON` and `build-undo [STEPS]` on the control endpoint: the game MCP's builder
//! (`horizon_client::builder`, the same JSON as `horizon-ctl build`) for a dedicated server, so an agent
//! builds through `POST /api/v1/world/build` or the server's MCP without a player in the world. It is the
//! game's own build (`runtime/builder_control.rs`) run in the overworld as an operator: roads and
//! terraforming read the ground, stairs and doors turn with a rotated build, a chunk that isn't loaded is
//! skipped and counted, and the blocks a build replaced go on an undo stack (30 builds) until the server
//! stops. Survival's item checks don't apply: the console builds.

use super::{Game, ServerState};
use horizon_client::builder::BuildRequest;
use serde_json::{Value, json};

/// `build-undo`'s argument: 1 when empty, else 1..=30.
pub(super) fn undo_steps(text: &str) -> Result<usize, String> {
    match text.trim() {
        "" => Ok(1),
        n => n
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=30).contains(n))
            .ok_or_else(|| format!("build-undo takes 1 to 30 steps, not {n}")),
    }
}

impl Game<'_> {
    /// `build JSON`: the build, or with `dry_run` what it would place.
    pub(super) fn build(&mut self, _state: &mut ServerState, text: &str) -> Value {
        let request: BuildRequest = match serde_json::from_str(text.trim()) {
            Ok(r) => r,
            Err(e) => return json!({ "error": format!("invalid build JSON: {e}") }),
        };
        match self.as_console_in_overworld(|g| g.build_on_server(request)) {
            Ok(reply) => reply,
            Err(e) => json!({ "error": e }),
        }
    }

    /// `build-undo [STEPS]`: puts back what the last builds replaced.
    pub(super) fn build_undo(&mut self, text: &str) -> Value {
        let steps = match undo_steps(text) {
            Ok(n) => n,
            Err(e) => return json!({ "error": e }),
        };
        match self.as_console_in_overworld(|g| g.undo_on_server(steps)) {
            Ok(reply) => reply,
            Err(e) => json!({ "error": e }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_takes_one_to_thirty_steps() {
        assert_eq!(undo_steps(""), Ok(1));
        assert_eq!(undo_steps(" 3 "), Ok(3));
        assert!(undo_steps("0").is_err());
        assert!(undo_steps("31").is_err());
        assert!(undo_steps("all").is_err());
    }
}
