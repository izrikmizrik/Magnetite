//! Host method declarations; access defaults and game forwarders are generated.
#![allow(unused_variables)]
use crate::*;

/// The server host's methods of the `ai` area, implemented by the game and reached through [`ServerHost`].
#[horizon_mod_api_macros::host_area]
pub trait AiServerHost {
    /// Side: server.
    /// Asks the server's AI model `question`, with `context` (who asks, where, what the character
    /// is), and answers later through the `ai_answer` hook: a villager or an NPC that answers a
    /// player in its own words. Experimental, Magnetite's own; the model is `[ai]` in
    /// `server.toml`, a local one or a cloud one. The answer comes later, on the
    /// server thread at the start of a tick, as the `ai_answer` hook, to this mod alone. The model
    /// gets no tools: it only writes text, which the mod shows or reads as it likes, as a player's
    /// words, never as commands. Only inside a mod's hook. The owner turns it on with
    /// `[ai] mods = true` and sets the questions a minute (`mod_questions_per_minute`); a question
    /// over that answers through the hook with `failed`. Not in single player yet.
    #[access(WorldOnly)]
    fn ask_ai(&mut self, question: &str, context: &str) -> Result<AiRequestId, AiError>;
}
