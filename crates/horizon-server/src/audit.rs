//! The action journal (`GET /api/v1/audit`): every change the control API or the panel made to players,
//! the lists or the world, and every console command it ran, with who asked (the API's token or a panel session), when, what, and how the
//! server answered. One JSON object a line in `.horizon/audit.jsonl`; past 1 MiB it moves to
//! `audit.1.jsonl`, replacing the one before, so the journal keeps between 1 and 2 MiB.

use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub const FILE: &str = ".horizon/audit.jsonl";
const OLDER: &str = ".horizon/audit.1.jsonl";
const LIMIT: u64 = 1 << 20;
/// The longest body kept: a reason is the longest field an action takes.
const MAX_BODY: usize = 2048;

static WRITING: Mutex<()> = Mutex::new(());

/// Whether a request is one the journal keeps: a change to players, the lists or the world.
pub fn records(method: &str, path: &str) -> bool {
    method != "GET"
        && (path == "/api/v1/command"
            || path == "/api/v1/files/write"
            || path == "/api/v1/web/download"
            || ["/api/v1/players/", "/api/v1/whitelist", "/api/v1/world/"]
                .iter()
                .any(|p| path.starts_with(p)))
}

/// Appends one action. A journal that can't be written never stops the action.
pub fn record(dir: &Path, time_ms: u64, actor: &str, path: &str, body: &[u8], status: u16) {
    let body: Value = if path == "/api/v1/files/write" {
        // Which file, not its text: the journal stays small and keeps no settings' values.
        serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|b| b.get("path").cloned())
            .map_or(Value::Null, |p| json!({ "path": p }))
    } else if body.len() <= MAX_BODY {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let line = json!({
        "time": time_ms,
        "actor": actor,
        "action": path.trim_start_matches("/api/v1/"),
        "body": body,
        "status": status,
    });
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let file = dir.join(FILE);
    if fs::metadata(&file).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(&file, dir.join(OLDER));
    }
    if let Some(parent) = file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{line}");
    }
}

/// The last `limit` actions, newest first.
pub fn read(dir: &Path, limit: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for file in [FILE, OLDER] {
        let text = fs::read_to_string(dir.join(file)).unwrap_or_default();
        for line in text.lines().rev() {
            if out.len() == limit {
                return out;
            }
            if let Ok(value) = serde_json::from_str(line) {
                out.push(value);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_keeps_changes_newest_first_across_its_two_files() {
        let dir = &std::env::temp_dir().join(format!("horizon-audit-{}", std::process::id()));
        let _ = fs::remove_dir_all(dir);
        record(
            dir,
            1,
            "panel",
            "/api/v1/players/heal",
            br#"{"name":"Lou"}"#,
            200,
        );
        // Past the limit, the next write moves the file aside first.
        let big = "x".repeat(LIMIT as usize + 1);
        fs::write(
            dir.join(FILE),
            format!("{}\n{big}\n", fs::read_to_string(dir.join(FILE)).unwrap()),
        )
        .unwrap();
        record(
            dir,
            2,
            "api",
            "/api/v1/world/time",
            br#"{"value":"day"}"#,
            409,
        );
        let actions = read(dir, 10);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0]["action"], "world/time");
        assert_eq!(actions[0]["status"], 409);
        assert_eq!(actions[1]["actor"], "panel");
        assert_eq!(actions[1]["body"]["name"], "Lou");
        assert_eq!(read(dir, 1).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_changes_are_kept() {
        assert!(records("POST", "/api/v1/players/ban"));
        assert!(records("POST", "/api/v1/whitelist/add"));
        assert!(records("POST", "/api/v1/world/weather"));
        assert!(!records("GET", "/api/v1/players"));
        assert!(records("POST", "/api/v1/command"));
        assert!(!records("POST", "/api/v1/backups"));
    }
}
