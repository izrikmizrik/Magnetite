//! A question to the server's AI model (`AiServerHost::ask_ai`), Magnetite's experiment: an NPC that
//! answers in its own words. The answer comes later, as the `ai_answer` hook.

/// A question a mod asked: unique while the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
// exhaustive: an opaque id the game builds and mods only compare
#[derive(horizon_mod_api_macros::Wire)]
pub struct AiRequestId(pub u64);

/// Why a question was not asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[derive(horizon_mod_api_macros::Wire)]
pub enum AiError {
    /// The caller is not inside a mod's hook, so no mod would hear the answer.
    NotInMod,
    /// No model here: the world doesn't run under `horizon-server`, or its owner didn't set
    /// `[ai] mods = true` (off by default).
    Off,
    /// The mod already waits for `MAX_AI_QUESTIONS` answers.
    TooMany,
    /// The question, with its context, is longer than `MAX_AI_QUESTION` bytes, or empty.
    TooLong,
}

/// How many answers one mod may wait for at once.
pub const MAX_AI_QUESTIONS: usize = 8;
/// The longest question with its context, in bytes.
pub const MAX_AI_QUESTION: usize = 16 * 1024;

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotInMod => "not inside a mod's hook",
            Self::Off => "no AI model on this server ([ai] mods = true in server.toml)",
            Self::TooMany => "too many questions wait for an answer",
            Self::TooLong => "the question is empty or too long",
        })
    }
}

impl std::error::Error for AiError {}
