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
    // 26.x keeps the overworld under dimensions/minecraft/overworld; older worlds at the top. The copy
    // keeps the world's own layout.
    let overworld = Path::new("dimensions/minecraft/overworld");
    let base = if world.join(overworld).is_dir() {
        overworld
    } else {
        Path::new("")
    };
    for kind in ["region", "entities", "poi"] {
        let (from_dir, to_dir) = (world.join(base).join(kind), to.join(base).join(kind));
        std::fs::create_dir_all(&to_dir).map_err(|e| e.to_string())?;
        for name in regions(center, radius + 2) {
            let from = from_dir.join(&name);
            if from.is_file() {
                std::fs::copy(&from, to_dir.join(&name)).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// Polls the camera's status until its player stands in a loaded world and the world is drawn: no chunk
/// pending, no light to spread, and for five seconds no chunk arrived and none was generated: the camera's
/// own server generates the chunks the copy lacks in batches, with pauses. (Sections meshed is no sign: it
/// counts every remesh, and something always remeshes; the warm-up gives the last meshes their time.)
fn wait_ready(control: &mut Control, limit: Duration) -> Result<(), String> {
    let until = Instant::now() + limit;
    let mut seen = (-1i64, -1i64);
    let mut still_since = Instant::now();
    loop {
        let status = control.ask("status").map_err(|e| e.to_string())?;
        let now = (
            status["chunks"].as_i64().unwrap_or(0),
            status["generated_chunks"].as_i64().unwrap_or(0),
        );
        if now != seen {
            seen = now;
            still_since = Instant::now();
        }
        if !status["player"].is_null()
            && status["pending_chunks"] == 0
            && status["dirty_light"].as_u64().unwrap_or(0) == 0
            && status["server"]["loaded"] != false
            && still_since.elapsed() >= Duration::from_secs(5)
        {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(format!(
                "the camera's world didn't settle in time: {} chunks, {} generated, {} pending, {} light updates;                  the last change {:.0} s ago",
                seen.0,
                seen.1,
                status["pending_chunks"],
                status["dirty_light"],
                still_since.elapsed().as_secs_f64()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Kills the camera when the photo is done or fails.
struct Camera(Option<std::process::Child>);
impl Drop for Camera {
    fn drop(&mut self) {
        let Some(child) = self.0.as_mut() else {
            return;
        };
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Puts the camera in a job that closes with this process, so a camera never outlives its server, even
/// one killed outright (a kept camera waits minutes for the next photo).
#[cfg(windows)]
fn tie_to_this_process(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    // One job for all the cameras; its handle stays open until this process ends, which closes it.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job as usize
    });
    if job != 0 {
        unsafe {
            AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
}

#[cfg(not(windows))]
fn tie_to_this_process(_child: &std::process::Child) {}

/// How long a camera waits for the next photo, its world and geometry in memory (in VRAM), before it closes.
const KEEP: Duration = Duration::from_secs(5 * 60);
/// After its world loaded, a new camera waits this long for its geometry before the first picture.
const WARM_UP: Duration = Duration::from_secs(5);

/// A running camera: its copy covers `radius` chunks around `center`.
struct Session {
    camera: Camera,
    control: Control,
    /// What the running game said to the save before the copy.
    saved: Value,
    save: PathBuf,
    center: [i32; 3],
    radius: i32,
    size: (u32, u32),
    last: Instant,
}

impl Session {
    /// Whether a shot fits what this camera loaded: the same size, and its area inside the copy.
    fn fits(&self, shot: &Shot) -> bool {
        fits(self.center, self.radius, self.size, shot)
    }
}

/// Chunks the copy holds past a camera's render distance, so the next shots nearby fit it.
const MARGIN: i32 = 8;

/// Whether a shot fits a camera drawing `radius` chunks at `size`, its copy made around `center`: it draws as
/// far, and what it draws lies in the copy.
fn fits(center: [i32; 3], radius: i32, size: (u32, u32), shot: &Shot) -> bool {
    let (dx, dz) = (
        (shot.center[0] - center[0]).abs() >> 4,
        (shot.center[2] - center[2]).abs() >> 4,
    );
    size == (shot.width, shot.height)
        && shot.radius <= radius
        && dx.max(dz) + shot.radius <= radius + MARGIN
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.control.ask("quit");
        // The camera exits (Camera's drop waits for it) before its copy goes.
        let camera = std::mem::replace(&mut self.camera, Camera(None));
        drop(camera);
        let _ = std::fs::remove_dir_all(&self.save);
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static REAPER: std::sync::Once = std::sync::Once::new();

/// Set when the world changed while a photo was being taken: the camera closes after it.
static STALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The world changed through the API (a build, an undo): the next photo copies it again. Never waits for
/// a photo being taken.
pub fn forget() {
    STALE.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut s) = SESSION.try_lock() {
        STALE.store(false, std::sync::atomic::Ordering::SeqCst);
        s.take();
    }
}

/// Closes a camera nobody used for [`KEEP`].
fn reap() {
    REAPER.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("photo camera".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(15));
                    // A photo being taken holds the lock: then the camera is in use anyway.
                    if let Ok(mut s) = SESSION.try_lock()
                        && s.as_ref().is_some_and(|s| s.last.elapsed() > KEEP)
                    {
                        s.take();
                    }
                }
            });
    });
}

/// Starts a camera on a fresh copy of the world around the shot, loaded and warmed up.
fn open(shared: &Arc<Shared>, shot: &Shot, camera_dir: &Path) -> Result<Session, (u16, String)> {
    let dir = &shared.dir;
    let config = horizon_server_launch::config::Config::load(dir).map_err(|e| (500, e))?;
    let program = horizon_server_launch::program_in(&config, dir, shared.install.as_ref())
        .map_err(|e| (409, e))?;
    let resources =
        horizon_server_launch::resources(&config, dir, Some(&program)).map_err(|e| (409, e))?;
    // What the running game holds in memory goes to the disk first; a stopped server's world is as it is.
    // A save that fails is said in the answer: the photo then shows the world as last saved.
    let saved = match Control::connect(dir) {
        Ok(mut game) => match game.ask("console save-all flush") {
            Ok(reply) => reply["output"].clone(),
            Err(e) => json!(format!("the save failed: {e}")),
        },
        Err(_) => json!("the game isn't running: the world as it is on the disk"),
    };
    let save = camera_dir.join("saves/photo");
    copy_world(
        &dir.join(&config.world.name),
        &save,
        shot.center,
        shot.radius + MARGIN,
    )
    .map_err(|e| (500, e))?;
    let endpoint = camera_dir.join("control.json");
    let _ = std::fs::remove_file(&endpoint);
    let mut command = Command::new(&program);
    command
        .arg("--resources")
        .arg(&resources)
        .arg("--game-dir")
        .arg(camera_dir)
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
        .current_dir(camera_dir)
        .env("HORIZON_NO_AUDIO", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    let child = command
        .spawn()
        .map_err(|e| (500, format!("{}: {e}", program.display())))?;
    tie_to_this_process(&child);
    let mut camera = Camera(Some(child));
    let opened = (|| -> Result<Control, String> {
        let until = Instant::now() + Duration::from_secs(60);
        let mut control = loop {
            if let Some(Ok(Some(code))) = camera.0.as_mut().map(|c| c.try_wait()) {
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
        // A still world: no random tick (grass, leaves, crops) and no clock changes a block, so the drawing
        // settles while chunks still load. The copy is a picture, not a world to play. 26.x names first.
        for rule in [
            "gamerule minecraft:random_tick_speed 0",
            "gamerule randomTickSpeed 0",
            "gamerule minecraft:advance_time false",
            "gamerule doDaylightCycle false",
            // The camera's eyes see in the dark, as a model reads a lit picture much better: night and
            // caves come out bright. Its own copy only; the server's players are untouched.
            "effect give Camera minecraft:night_vision infinite 0 true",
        ] {
            let _ = control.ask(&format!("command {rule}"));
        }
        wait_ready(&mut control, load_time(shot))?;
        Ok(control)
    })();
    match opened {
        Ok(control) => Ok(Session {
            saved,
            camera,
            control,
            save,
            center: shot.center,
            radius: shot.radius,
            size: (shot.width, shot.height),
            last: Instant::now(),
        }),
        Err(e) => {
            drop(camera);
            let _ = std::fs::remove_dir_all(&save);
            Err((502, e))
        }
    }
}

/// A far shot loads many more chunks: 64 is 16 641 of them.
fn load_time(shot: &Shot) -> Duration {
    Duration::from_secs(120 + 8 * shot.radius as u64)
}

/// `POST /api/v1/world/photo`.
pub fn take(shared: &Arc<Shared>, body: &Value) -> Result<Value, (u16, String)> {
    let shot = shot(body).map_err(|e| (400, e))?;
    let Ok(mut session) = SESSION.try_lock() else {
        return Err((409, "a photo is being taken: ask again in a minute".into()));
    };
    reap();
    let dir = &shared.dir;
    let camera_dir =
        std::path::absolute(dir.join(".horizon/camera")).map_err(|e| (500, e.to_string()))?;
    if STALE.swap(false, std::sync::atomic::Ordering::SeqCst)
        || session.as_ref().is_some_and(|s| !s.fits(&shot))
    {
        session.take();
    }
    let fresh = session.is_none();
    if fresh {
        *session = Some(open(shared, &shot, &camera_dir)?);
    }
    let s = session.as_mut().expect("opened above");
    let result = (|| -> Result<Value, String> {
        let control = &mut s.control;
        let [x, y, z] = shot.center;
        control
            .ask(&format!("tp {x} {y} {z}"))
            .map_err(|e| e.to_string())?;
        wait_ready(control, load_time(&shot))?;
        if fresh {
            std::thread::sleep(WARM_UP);
        }
        if let Some(time) = shot.time {
            // Through the camera's own server: its clock is the one the camera draws.
            let _ = control.ask(&format!("command time set {time}"));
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
        std::fs::copy(&taken, &path).map_err(|e| e.to_string())?;
        let bytes = std::fs::metadata(&path)
            .map(|m| m.len())
            .map_err(|_| "no picture was written".to_owned())?;
        Ok(
            json!({ "path": rel, "bytes": bytes, "camera": reply, "reused": !fresh, "saved": s.saved }),
        )
    })();
    match result {
        Ok(v) => {
            s.last = Instant::now();
            if STALE.swap(false, std::sync::atomic::Ordering::SeqCst) {
                session.take();
            }
            Ok(v)
        }
        Err(e) => {
            // A camera that failed once is not trusted with the next photo.
            session.take();
            Err((502, e))
        }
    }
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
    fn a_camera_is_kept_for_shots_inside_what_it_loaded() {
        // A camera loaded 20 chunks around the origin at 1280x720.
        let fits = |center: [i32; 3], radius: i32, size: (u32, u32)| {
            let shot = Shot {
                args: vec![],
                center,
                time: None,
                radius,
                width: size.0,
                height: size.1,
            };
            super::fits([0, 64, 0], 20, (1280, 720), &shot)
        };
        assert!(fits([0, 64, 0], 12, (1280, 720)));
        assert!(
            fits([120, 64, -60], 12, (1280, 720)),
            "7 chunks away, 12 around: inside its copy"
        );
        assert!(
            !fits([300, 64, 0], 12, (1280, 720)),
            "18 chunks away: past its copy"
        );
        assert!(
            !fits([0, 64, 0], 24, (1280, 720)),
            "a farther view than it draws"
        );
        assert!(!fits([0, 64, 0], 12, (1920, 1080)), "another size");
    }

    #[test]
    fn the_regions_around_the_shot_are_copied() {
        assert_eq!(
            regions([0, 64, 0], 8),
            ["r.-1.-1.mca", "r.-1.0.mca", "r.0.-1.mca", "r.0.0.mca"]
        );
        assert_eq!(regions([300, 64, 300], 2), ["r.0.0.mca"]);
    }

    #[test]
    fn a_26_world_is_copied_in_its_own_layout() {
        let root = std::env::temp_dir().join(format!("horizon-photo-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let world = root.join("world");
        let region = world.join("dimensions/minecraft/overworld/region");
        std::fs::create_dir_all(&region).unwrap();
        std::fs::write(world.join("level.dat"), b"level").unwrap();
        std::fs::write(region.join("r.0.0.mca"), b"near").unwrap();
        std::fs::write(region.join("r.9.9.mca"), b"far").unwrap();
        let to = root.join("copy");
        copy_world(&world, &to, [0, 64, 0], 8).unwrap();
        let copied = to.join("dimensions/minecraft/overworld/region");
        assert_eq!(std::fs::read(copied.join("r.0.0.mca")).unwrap(), b"near");
        assert!(
            !copied.join("r.9.9.mca").exists(),
            "only the regions around the shot"
        );
        assert!(
            !to.join("region/r.0.0.mca").exists(),
            "not in the old layout"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
