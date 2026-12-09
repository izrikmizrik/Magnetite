//! `POST /api/v1/world/photo` (MCP `photo`): a picture of the world for an agent, the panel, a server list's
//! preview. A dedicated server has no renderer, so the supervisor takes it with the game itself, without a
//! window: it saves the world, copies the regions around the shot into `.horizon/camera/saves/photo`, starts
//! the game there `--offscreen` as single player, and asks its control endpoint for the game MCP's `photo` (a
//! detached camera; no interface). The running server is never touched beyond `save-all`.
//!
//! The caller picks the shot: a box to frame (`box`, `view` iso_ne... top, street, `distance`) or a camera
//! (`from`, `target`), `fov`, `time` of day, `width` and `height`, and `render_distance` (2 to 64 chunks; by
//! default what the shot reaches, 12 at least). One photo at a time; the picture goes to
//! `screenshots/` and the answer names it. Without a GPU the game's software adapter draws it, slower.

use crate::api::Shared;
use crate::engine::Control;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Chunks drawn around the shot unless the caller says (`render_distance`, 2 to 64): enough for what it frames.
const MIN_RADIUS: i32 = 12;
const MAX_RADIUS: i32 = 64;
const MAX_SIDE: u32 = 3840;
static BUSY: Mutex<()> = Mutex::new(());

/// A checked request.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// The game's `photo` arguments after the path.
    pub args: Vec<String>,
    /// Where the camera player waits: the chunks around it load.
    pub center: [i32; 3],
    pub time: Option<i64>,
    /// The camera's render distance in chunks, and the copy's radius.
    pub radius: i32,
    pub width: u32,
    pub height: u32,
}

fn ints<const N: usize>(v: &Value, name: &str) -> Result<Option<[i64; N]>, String> {
    if v.is_null() {
        return Ok(None);
    }
    let list: Vec<i64> = v
        .as_array()
        .ok_or(format!("{name} is a list of {N} numbers"))?
        .iter()
        .map(|n| n.as_f64().map(|f| f.floor() as i64))
        .collect::<Option<_>>()
        .ok_or(format!("{name} is a list of {N} numbers"))?;
    list.try_into()
        .map(Some)
        .map_err(|_| format!("{name} is a list of {N} numbers"))
}

const VIEWS: [&str; 10] = [
    "iso_ne", "iso_nw", "iso_se", "iso_sw", "top", "north", "south", "east", "west", "street",
];

/// Reads a request into the game's arguments.
pub fn shot(body: &Value) -> Result<Shot, String> {
    let fov = body["fov"].as_f64().unwrap_or(70.0).clamp(20.0, 120.0);
    let mut args = Vec::new();
    // How far the shot reaches, in blocks from where the camera waits: what it must draw.
    let mut reach = 0i64;
    let center = if let Some(b) = ints::<6>(&body["box"], "box")? {
        let view = body["view"].as_str().unwrap_or("iso_ne");
        if !VIEWS.contains(&view) {
            return Err(format!("view is one of {}", VIEWS.join(", ")));
        }
        let distance = body["distance"].as_f64().unwrap_or(1.0).clamp(0.2, 10.0);
        args.extend([
            "--box".into(),
            b.map(|n| n.to_string()).join(","),
            "--view".into(),
            view.into(),
            "--distance".into(),
            format!("{distance}"),
        ]);
        // The iso and side views stand back about the box's size times the distance.
        let size = (b[3] - b[0])
            .abs()
            .max((b[5] - b[2]).abs())
            .max((b[4] - b[1]).abs());
        reach = (size as f64 * (1.0 + 2.0 * distance)) as i64;
        [
            ((b[0] + b[3]) / 2) as i32,
            b[1].max(b[4]) as i32 + 2,
            ((b[2] + b[5]) / 2) as i32,
        ]
    } else if let Some(from) = ints::<3>(&body["from"], "from")? {
        args.extend(["--from".into(), from.map(|n| n.to_string()).join(",")]);
        if let Some(target) = ints::<3>(&body["target"], "target")? {
            args.extend(["--target".into(), target.map(|n| n.to_string()).join(",")]);
            reach = (target[0] - from[0]).abs().max((target[2] - from[2]).abs()) * 2;
        }
        from.map(|n| n as i32)
    } else {
        return Err("send box [x1,y1,z1,x2,y2,z2] to frame, or from [x,y,z] (and target) to place the camera".into());
    };
    args.extend(["--fov".into(), format!("{fov}")]);
    let side = |key: &str, default: u32| {
        body[key]
            .as_u64()
            .map_or(default, |v| v.clamp(64, u64::from(MAX_SIDE)) as u32)
    };
    let radius = match body["render_distance"].as_i64() {
        Some(r) => r.clamp(2, i64::from(MAX_RADIUS)) as i32,
        None => ((reach / 16 + 2) as i32).clamp(MIN_RADIUS, MAX_RADIUS),
    };
    Ok(Shot {
        args,
        center,
        radius,
        time: body["time"].as_i64().map(|t| t.rem_euclid(24000)),
        width: side("width", 1280),
        height: side("height", 720),
    })
}

/// The region files (`r.X.Z.mca`) that hold the chunks within `radius` of a block.
pub fn regions(center: [i32; 3], radius: i32) -> Vec<String> {
    let (cx, cz) = (center[0] >> 4, center[2] >> 4);
    let mut out = Vec::new();
    for rx in (cx - radius) >> 5..=(cx + radius) >> 5 {
        for rz in (cz - radius) >> 5..=(cz + radius) >> 5 {
            out.push(format!("r.{rx}.{rz}.mca"));
        }
    }
    out
}

/// The world's copy the camera opens: level.dat and the regions around the shot (terrain, entities, poi).
fn copy_world(world: &Path, to: &Path, center: [i32; 3], radius: i32) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    std::fs::copy(world.join("level.dat"), to.join("level.dat"))
        .map_err(|e| format!("the world's level.dat: {e}"))?;
    for kind in ["region", "entities", "poi"] {
        std::fs::create_dir_all(to.join(kind)).map_err(|e| e.to_string())?;
        for name in regions(center, radius + 2) {
            let from = world.join(kind).join(&name);
            if from.is_file() {
                std::fs::copy(&from, to.join(kind).join(&name)).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// Polls the camera's status until its player stands in a loaded world and the world is drawn: no chunk
/// pending, no light to spread, and no new section meshed for two seconds.
fn wait_ready(control: &mut Control, limit: Duration) -> Result<(), String> {
    let until = Instant::now() + limit;
    let mut meshed = -1i64;
    let mut still_since = Instant::now();
    loop {
        let status = control.ask("status").map_err(|e| e.to_string())?;
        let now_meshed = status["meshed_sections"].as_i64().unwrap_or(0);
        if now_meshed != meshed {
            meshed = now_meshed;
            still_since = Instant::now();
        }
        if !status["player"].is_null()
            && status["pending_chunks"] == 0
            && status["dirty_light"].as_u64().unwrap_or(0) == 0
            && status["server"]["loaded"] != false
            && still_since.elapsed() >= Duration::from_secs(2)
        {
            return Ok(());
        }
        if Instant::now() > until {
            return Err("the camera's world didn't load in time".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Kills the camera when the photo is done or fails.
struct Camera(std::process::Child);
impl Drop for Camera {
    fn drop(&mut self) {
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `POST /api/v1/world/photo`.
pub fn take(shared: &Arc<Shared>, body: &Value) -> Result<Value, (u16, String)> {
    let shot = shot(body).map_err(|e| (400, e))?;
    let Ok(_one) = BUSY.try_lock() else {
        return Err((409, "a photo is being taken: ask again in a minute".into()));
    };
    let dir = &shared.dir;
    let config = horizon_server_launch::config::Config::load(dir).map_err(|e| (500, e))?;
    let program = horizon_server_launch::program_in(&config, dir, shared.install.as_ref())
        .map_err(|e| (409, e))?;
    let resources =
        horizon_server_launch::resources(&config, dir, Some(&program)).map_err(|e| (409, e))?;
    // What the running game holds in memory goes to the disk first; a stopped server's world is as it is.
    if let Ok(mut game) = Control::connect(dir) {
        let _ = game.ask("console save-all flush");
    }
    let camera_dir =
        std::path::absolute(dir.join(".horizon/camera")).map_err(|e| (500, e.to_string()))?;
    let save = camera_dir.join("saves/photo");
    copy_world(
        &dir.join(&config.world.name),
        &save,
        shot.center,
        shot.radius,
    )
    .map_err(|e| (500, e))?;
    let endpoint = camera_dir.join("control.json");
    let _ = std::fs::remove_file(&endpoint);
    let mut command = Command::new(&program);
    command
        .arg("--resources")
        .arg(&resources)
        .arg("--game-dir")
        .arg(&camera_dir)
        .arg("--control-socket")
        .arg(&endpoint)
        .args([
            "--offscreen",
            "--quickPlaySingleplayer",
            "photo",
            "--name",
            "Camera",
        ])
        .args([
            "--width",
            &shot.width.to_string(),
            "--height",
            &shot.height.to_string(),
        ])
        .args(["--render-distance", &shot.radius.to_string()])
        .current_dir(&camera_dir)
        .env("HORIZON_NO_AUDIO", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    let mut camera = Camera(
        command
            .spawn()
            .map_err(|e| (500, format!("{}: {e}", program.display())))?,
    );
    let result = (|| -> Result<Value, String> {
        let until = Instant::now() + Duration::from_secs(60);
        // A far shot loads many more chunks: 64 is 16 641 of them.
        let load_time = Duration::from_secs(120 + 8 * shot.radius as u64);
        let mut control = loop {
            if let Ok(Some(code)) = camera.0.try_wait() {
                return Err(format!("the camera stopped at once ({code})"));
            }
            if let Ok(c) = Control::connect_at(&endpoint) {
                break c;
            }
            if Instant::now() > until {
                return Err("the camera didn't start in a minute".into());
            }
            std::thread::sleep(Duration::from_millis(300));
        };
        control
            .set_reply_timeout(Duration::from_secs(120))
            .map_err(|e| e.to_string())?;
        wait_ready(&mut control, load_time)?;
        let [x, y, z] = shot.center;
        control
            .ask(&format!("tp {x} {y} {z}"))
            .map_err(|e| e.to_string())?;
        wait_ready(&mut control, load_time)?;
        if let Some(time) = shot.time {
            let _ = control.ask(&format!("time {time}"));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let rel = format!("screenshots/photo-{stamp}.png");
        let path: PathBuf = dir.join(&rel);
        std::fs::create_dir_all(dir.join("screenshots")).map_err(|e| e.to_string())?;
        // The camera writes in its own folder (its working directory): a command's words split at spaces,
        // and a server folder's path may hold some.
        let taken = camera_dir.join("photo.png");
        let _ = std::fs::remove_file(&taken);
        let reply = control
            .ask(&format!("photo photo.png {}", shot.args.join(" ")))
            .map_err(|e| e.to_string())?;
        if let Some(e) = reply.get("error") {
            return Err(format!("the camera: {e}"));
        }
        // The picture is written after the next frame.
        let until = Instant::now() + Duration::from_secs(30);
        while !taken.is_file() || std::fs::metadata(&taken).is_ok_and(|m| m.len() == 0) {
            if Instant::now() > until {
                return Err("no picture was written".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        std::thread::sleep(Duration::from_millis(300));
        let _ = control.ask("quit");
        std::fs::copy(&taken, &path).map_err(|e| e.to_string())?;
        let bytes = std::fs::metadata(&path)
            .map(|m| m.len())
            .map_err(|_| "no picture was written".to_owned())?;
        Ok(json!({ "path": rel, "bytes": bytes, "camera": reply }))
    })();
    drop(camera);
    let _ = std::fs::remove_dir_all(&save);
    result.map_err(|e| (502, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_frames_and_a_camera_is_placed() {
        let s = shot(
            &json!({ "box": [0, 60, 0, 31, 80, 15], "view": "top", "time": 30000, "width": 99999 }),
        )
        .unwrap();
        assert_eq!(s.args[..4], ["--box", "0,60,0,31,80,15", "--view", "top"]);
        assert_eq!(s.center, [15, 82, 7]);
        assert_eq!((s.time, s.width), (Some(6000), 3840));
        assert_eq!(s.radius, 12, "a small box needs no more than the least");
        let far = shot(&json!({ "box": [0, 60, 0, 600, 80, 600], "distance": 2.0 })).unwrap();
        assert_eq!(far.radius, 64, "a big one as much as it takes, 64 at most");
        let set = shot(&json!({ "from": [0, 90, 0], "render_distance": 40 })).unwrap();
        assert_eq!(set.radius, 40);
        let s = shot(&json!({ "from": [10, 90, -5], "target": [0, 64, 0], "fov": 300 })).unwrap();
        assert_eq!(
            s.args,
            ["--from", "10,90,-5", "--target", "0,64,0", "--fov", "120"]
        );
        assert!(shot(&json!({ "box": [0, 0, 0], "view": "top" })).is_err());
        assert!(shot(&json!({ "box": [0, 0, 0, 1, 1, 1], "view": "sideways" })).is_err());
        assert!(shot(&json!({})).is_err());
    }

    #[test]
    fn the_regions_around_the_shot_are_copied() {
        assert_eq!(
            regions([0, 64, 0], 8),
            ["r.-1.-1.mca", "r.-1.0.mca", "r.0.-1.mca", "r.0.0.mca"]
        );
        assert_eq!(regions([300, 64, 300], 2), ["r.0.0.mca"]);
    }
}
