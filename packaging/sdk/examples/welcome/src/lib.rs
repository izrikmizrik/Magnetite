//! A server-side mod: a `/welcome` command and a reminder a minute after a player joins. Only the
//! server runs it; players join with a clean game (docs/magnetite/server-mods.md). Each method of
//! `Hooks` is one moment in the game; implement the ones the mod needs.
use mod_api::*;

/// The token of the mod's own scheduled task.
const REMINDER: u64 = 1;

#[derive(Default)]
struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        // `/welcome` for everyone, `/welcome reload` for operators (permission level 4).
        event
            .commands
            .extend([Command::new("welcome"), Command::op("welcome reload", 4)]);
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut RunModCommandEvent<'_>,
    ) -> Flow {
        let path: Vec<&str> = event.command.literals.iter().map(String::as_str).collect();
        let reply = match path.as_slice() {
            ["welcome"] => "Hello from Welcome!",
            ["welcome", "reload"] => "Welcome: settings reloaded.",
            // Another mod's command: leave it to that mod.
            _ => return Flow::Continue,
        };
        let _ = host.commands().feedback(Text::literal(reply));
        Flow::Cancel
    }

    fn player_logged_in(&self, host: &mut dyn ServerHost, _: &mut PlayerLoggedInEvent<'_>) {
        // 1200 ticks: a minute at 20 ticks a second.
        let _ = host.schedule_task(1200, REMINDER);
    }

    fn scheduled_task(&self, host: &mut dyn ServerHost, event: &mut ScheduledTaskEvent<'_>) {
        // Every mod hears every task: keep our own.
        if event.owner != "welcome" || event.token != REMINDER {
            return;
        }
        let _ = host.messages().broadcast(Text::literal("Try /welcome"));
    }
}
