//! A client-side mod: the tooltip of an item link in the chat, a book or a dialog becomes the
//! item's id and count. Only this player's game runs it. Each method of `Hooks` is one moment in
//! the game; implement the ones the mod needs.
use mod_api::text::TextHover;
use mod_api::{ClientHost, ComponentHoverEvent, Flow, Hooks, Text};

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn component_hover(&self, _: &dyn ClientHost, event: &mut ComponentHoverEvent<'_>) -> Flow {
        let TextHover::Item { id: item, count, .. } = event.hover else {
            return Flow::Continue;
        };
        let lines = [Text::literal(format!("{item} x{count}"))];
        let at = [event.x as f32, event.y as f32];
        // When the lines don't go through, the game draws the hover as usual.
        match event.draw.gui_tooltip(&lines, at) {
            Ok(()) => Flow::Cancel,
            Err(_) => Flow::Continue,
        }
    }
}
