//! Code and content in one wasm mod: `data/` and `assets/` add a glowing amethyst block, and the
//! code greets every player who joins.
use mod_api::{self, Hooks, PlayerLoggedInEvent, ServerHost, Text};

#[derive(Default)]
struct Greeter;

#[mod_api::horizon_mod]
impl Hooks for Greeter {
    /// A player joined the server: greet them.
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        let line = format!("Hello, {}! Craft a glowing amethyst: amethyst block + glowstone dust.", event.name);
        if let Some(player) = host.player(event.player) {
            let _ = player.tell(host, Text::literal(line));
        }
    }
}
