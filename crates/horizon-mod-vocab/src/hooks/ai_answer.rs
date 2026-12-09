//! The `ai_answer` hook: declarations the mod API generator reads (see `hooks/mod.rs`).

pub trait Hooks {
    /// The answer to the question mod `mod_id` asked with `ask_ai`: `request` is the id `ask_ai`
    /// returned and `text` the model's words. With `failed` the model gave none and `text` says
    /// why (over the owner's quota, the model unreachable, the server stopped). Experimental, server-side,
    /// at the start of a server tick; only mod `mod_id` hears it.
    #[hook(
        side = "server",
        contract = "listen",
        owner = "mod_id",
        neoforge = "none (Magnetite's own: the server's AI model)",
        cancellable = false
    )]
    fn ai_answer();
}
