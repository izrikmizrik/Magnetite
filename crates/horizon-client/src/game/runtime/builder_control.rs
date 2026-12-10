// game-module-cfg: feature = "agent-control"
//! Control-socket building commands: `terrain-map`, `search-blocks`, `build`,
//! `build-script`, `build-scripts`, `build-undo`, `blueprint-save`,
//! `blueprint-place`, `blueprint-list`, `blueprint-delete`, and `photo`.
//! Creative mode allows unlimited block placement and terraforming; survival
//! mode checks and consumes matching items from the player's inventory.

use super::Game;
use super::agent::{Handled, parse_args};
use super::blockctl::parse_state;
use horizon_client::Result;
use horizon_client::builder::{
    self, Blueprint, BuildRequest, BuildScript, FilterMode, MAX_BUILD_BLOCKS,
    MAX_GROUND_ADAPT_DEPTH, MAX_TERRAIN_CELLS, MirrorMode, PhotoView, ScriptStep, VoxelIntent,
    compress_to_commands, compute_photo_pose, normalize_rotation, parse_build_script,
    plan_survival_costs, remap_block_state, requires_creative, transform_blueprint_pos,
    transform_local, validate_blueprint_name, yaw_pitch_to,
};
use horizon_client::items::ItemStack;
use horizon_client::studio::StudioFreecam;
use horizon_world::registry::BlockStateId;
use horizon_world::worldgen::structure::{Mirror, Rotation};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

pub(super) const HELP: &[&str] = &[
    "terrain-map X1 Z1 X2 Z2 [--step N]  compact 2D heightmap, surface blocks and water",
    "search-blocks QUERY [--tag TAG] [--limit N]  find block ids, items and properties",
    "build JSON                     build shapes, roofs, roads, palettes or terraform",
    "build-script NAME [--x X --y Y --z Z] [--rotation 0|90|180|270] [--mirror none|left_right|front_back] [--check]  validate & run builds/<NAME>.json",
    "build-scripts                  list and pre-check JSON build scripts in builds/",
    "build-undo [STEPS]             undo the last 1..N builds",
    "blueprint-save NAME X1 Y1 Z1 X2 Y2 Z2 [--include-air]  save region as reusable blueprint",
    "blueprint-place NAME X Y Z [--rotation 0|90|180|270] [--mirror none|left_right|front_back] [--remap JSON] [--ground-adapt] [--dry-run]  place blueprint",
    "blueprint-list                 list saved blueprints",
    "blueprint-delete NAME          delete a saved blueprint",
    "photo PATH [--box X1,Y1,Z1,X2,Y2,Z2] [--view VIEW] [--distance SCALE] [--from X,Y,Z] [--target TX,TY,TZ] [--yaw Y] [--pitch P] [--fov F] [--show-hud]  detached camera photo",
];

const MAX_UNDO_DEPTH: usize = 30;
const REMOTE_COMMANDS_PER_TICK: usize = 4;

#[derive(Default)]
pub(in crate::game) struct BuilderState {
    undo_stack: Vec<UndoEntry>,
    blueprints: HashMap<String, Blueprint>,
    remote_job: Option<RemoteBuildJob>,
    photo_restore: Option<PhotoRestore>,
    /// A photo's picture, asked for once the camera stood still at its place for some frames.
    photo_wait: Option<(horizon_client::gfx::ScreenshotRequest, u32)>,
}

/// Frames a photo's camera stands at its place before the picture: the cave culling search, which runs on
/// a worker a frame behind, and the sections it lets in catch up with the new place.
const PHOTO_FRAMES: u32 = 10;

struct PhotoRestore {
    prev_freecam: StudioFreecam,
    prev_hide_gui: bool,
    prev_cave_culling: bool,
}

struct UndoEntry {
    /// `(pos, previous_blockstate_string)`
    previous: Vec<([i32; 3], String)>,
    /// Items consumed in survival mode (refunded on local undo).
    consumed: BTreeMap<String, u32>,
}

struct RemoteBuildJob {
    commands: VecDeque<String>,
    sent: usize,
    total: usize,
    last_tick: u64,
    baseline_chat: Vec<String>,
    reply: Sender<String>,
    summary: Value,
}

#[derive(Clone)]
pub(in crate::game) struct StagedIntent {
    intent: VoxelIntent,
    transforms: Vec<(MirrorMode, i32)>,
}

struct ResolvedPlacement {
    pos: [i32; 3],
    target_state: BlockStateId,
    target_state_str: String,
    target_block_name: String,
    target_is_air: bool,
}

fn to_structure_rotation(rot: i32) -> Rotation {
    match rot.rem_euclid(360) {
        90 => Rotation::Clockwise90,
        180 => Rotation::Clockwise180,
        270 => Rotation::Counterclockwise90,
        _ => Rotation::None,
    }
}

fn to_structure_mirror(mirror: MirrorMode) -> Mirror {
    match mirror {
        MirrorMode::None => Mirror::None,
        MirrorMode::LeftRight => Mirror::LeftRight,
        MirrorMode::FrontBack => Mirror::FrontBack,
    }
}

fn blueprints_dir() -> PathBuf {
    horizon_client::logging::player_dir().join("horizon-blueprints")
}

fn blueprint_path(name: &str) -> Result<PathBuf> {
    validate_blueprint_name(name).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    Ok(blueprints_dir().join(format!("{name}.json")))
}

fn scripts_dir() -> PathBuf {
    horizon_client::logging::player_dir().join("builds")
}

fn script_path(name: &str) -> Result<PathBuf> {
    validate_blueprint_name(name).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    Ok(scripts_dir().join(format!("{name}.json")))
}

fn parse_mirror(s: &str) -> Result<MirrorMode> {
    match s {
        "none" => Ok(MirrorMode::None),
        "left_right" => Ok(MirrorMode::LeftRight),
        "front_back" => Ok(MirrorMode::FrontBack),
        _ => Err(format!("mirror must be none, left_right, or front_back, not {s}").into()),
    }
}

fn normalize_block_name(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

fn parse_vec3_csv(s: &str) -> Result<[f64; 3]> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(format!("expected X,Y,Z coordinates, got {s}").into());
    }
    Ok([parts[0].parse()?, parts[1].parse()?, parts[2].parse()?])
}

fn parse_box_csv(s: &str) -> Result<([i32; 3], [i32; 3])> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 6 {
        return Err(format!("expected X1,Y1,Z1,X2,Y2,Z2 box, got {s}").into());
    }
    let a: [i32; 3] = [parts[0].parse()?, parts[1].parse()?, parts[2].parse()?];
    let b: [i32; 3] = [parts[3].parse()?, parts[4].parse()?, parts[5].parse()?];
    Ok((
        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
    ))
}

fn parse_builder_flag_args<'a>(words: &[&'a str]) -> super::agent::Args<'a> {
    let mut args = parse_args(words);
    let value_flags = [
        "step", "tag", "limit", "rotation", "mirror", "remap", "x", "y", "z", "box", "view",
        "distance", "from", "target", "yaw", "pitch", "fov",
    ];
    let mut pos = Vec::new();
    let mut i = 0;
    args.flags.clear();
    while i < words.len() {
        let w = words[i];
        if let Some(flag) = w.strip_prefix("--") {
            if let Some((k, v)) = flag.split_once('=') {
                args.flags.insert(k, Some(v));
            } else if value_flags.contains(&flag) && i + 1 < words.len() {
                args.flags.insert(flag, Some(words[i + 1]));
                i += 1;
            } else {
                args.flags.insert(flag, None);
            }
        } else {
            pos.push(w);
        }
        i += 1;
    }
    args.pos = pos;
    args
}

fn collect_script_blueprints(script: &BuildScript, out: &mut Vec<String>) {
    for step in &script.steps {
        if let ScriptStep::Blueprint { blueprint, .. } = step
            && !out.contains(blueprint)
        {
            out.push(blueprint.clone());
        }
    }
}

impl Game<'_> {
    /// Restore freecam & HUD state saved before a `photo` capture.
    pub(in crate::game) fn restore_photo_camera(&mut self) {
        if let Some(r) = self.builder.photo_restore.take() {
            self.studio.freecam = r.prev_freecam;
            self.ui.hide_gui = r.prev_hide_gui;
            self.settings.horizon.cave_culling = r.prev_cave_culling;
        }
    }

    /// Cancel any in-flight remote build job (called on `stop` or disconnect).
    pub(super) fn builder_cancel(&mut self, why: &str) {
        self.restore_photo_camera();
        self.builder.photo_wait = None;
        if let Some(job) = self.builder.remote_job.take() {
            let msg = json!({
                "error": why,
                "cancelled": true,
                "sent": job.sent,
                "total": job.total,
            })
            .to_string();
            let _ = job.reply.send(msg);
        }
    }

    /// Tick-paced command sender for remote multiplayer builds.
    pub(super) fn poll_builder(&mut self) {
        if let Some((request, frames)) = self.builder.photo_wait.take() {
            if frames == 0 {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.screenshot = Some(request);
                }
            } else {
                self.builder.photo_wait = Some((request, frames - 1));
            }
        }
        let Some(mut job) = self.builder.remote_job.take() else {
            return;
        };
        if self.remote.is_none() && self.integrated.is_none() {
            let _ = job.reply.send(
                json!({ "error": "disconnected during remote build", "kind": "state" }).to_string(),
            );
            return;
        }
        if job.sent > 0 {
            let recent = self.ui.chat.recent_lines(6);
            for line in &recent {
                if job.baseline_chat.contains(line) {
                    continue;
                }
                let lower = line.to_ascii_lowercase();
                if lower.contains("unknown or incomplete command")
                    || lower.contains("unknown command")
                    || lower.contains("do not have permission")
                    || lower.contains("insufficient permissions")
                {
                    let _ = job.reply.send(
                        json!({
                            "error": format!("server rejected command: {line}"),
                            "kind": "state",
                            "sent": job.sent,
                            "total": job.total,
                        })
                        .to_string(),
                    );
                    return;
                }
            }
        }
        if self.ticks != job.last_tick {
            job.last_tick = self.ticks;
            for _ in 0..REMOTE_COMMANDS_PER_TICK {
                let Some(cmd) = job.commands.pop_front() else {
                    break;
                };
                self.send_signed_chat_input(&cmd);
                job.sent += 1;
            }
        }
        if job.commands.is_empty() {
            let _ = job.reply.send(job.summary.to_string());
        } else {
            self.builder.remote_job = Some(job);
        }
    }

    pub(super) fn builder_command(
        &mut self,
        words: &[&str],
        line: &str,
        reply: &Sender<String>,
    ) -> Result<Handled> {
        let Some(&cmd) = words.first() else {
            return Ok(Handled::No);
        };
        match cmd {
            "terrain-map" => {
                self.require_world()?;
                let a = parse_builder_flag_args(&words[1..]);
                let int = |i: usize, what: &str| -> Result<i32> {
                    a.pos
                        .get(i)
                        .ok_or_else(|| format!("missing {what}"))?
                        .parse()
                        .map_err(|_| format!("{what} must be an integer").into())
                };
                let (x1, z1, x2, z2) = (int(0, "x1")?, int(1, "z1")?, int(2, "x2")?, int(3, "z2")?);
                let step = a.num("step", 1.0)?.round() as i32;
                if step < 1 {
                    return Err("step must be >= 1".into());
                }
                let lo = [x1.min(x2), z1.min(z2)];
                let hi = [x1.max(x2), z1.max(z2)];
                let width = (hi[0] - lo[0]) / step + 1;
                let depth = (hi[1] - lo[1]) / step + 1;
                if (width as usize) * (depth as usize) > MAX_TERRAIN_CELLS {
                    return Err(format!(
                        "terrain-map has {}x{}={} cells (max {MAX_TERRAIN_CELLS}); increase --step",
                        width,
                        depth,
                        width * depth
                    )
                    .into());
                }
                let value = if let Some(server) = &self.integrated {
                    server
                        .call(move |g| g.in_owner_level(move |g| g.terrain_map_json(lo, hi, step)))
                        .ok_or(super::integrated::NO_ANSWER)?
                } else {
                    self.terrain_map_json(lo, hi, step)
                };
                Ok(Handled::Reply(value))
            }
            "search-blocks" => {
                let a = parse_builder_flag_args(&words[1..]);
                let query = a
                    .pos
                    .first()
                    .copied()
                    .ok_or("search-blocks QUERY [--tag TAG] [--limit N]")?;
                let tag = a.flags.get("tag").and_then(|v| *v);
                let limit = (a.num("limit", 40.0)?.round() as usize).clamp(1, 200);
                Ok(Handled::Reply(self.search_blocks_json(query, tag, limit)))
            }
            "build" => {
                self.require_world()?;
                let json_str = line.trim_start().strip_prefix("build").unwrap_or("").trim();
                if json_str.is_empty() {
                    return Err("build requires a JSON object".into());
                }
                let req: BuildRequest = serde_json::from_str(json_str)
                    .map_err(|e| format!("invalid build JSON: {e}"))?;
                if !self.creative && requires_creative(&req) {
                    return Err("flatten and smooth terraforming require creative mode".into());
                }
                self.execute_build_request(req, reply)
            }
            "build-scripts" => Ok(Handled::Reply(self.list_scripts_json())),
            "build-script" => {
                self.require_world()?;
                let a = parse_builder_flag_args(&words[1..]);
                let name = a.pos.first().copied().ok_or("build-script NAME")?;
                let path = script_path(name)?;
                if !path.is_file() {
                    return Err(
                        format!("build script {name} not found at {}", path.display()).into(),
                    );
                }
                let raw = std::fs::read_to_string(&path)?;
                let mut script = parse_build_script(&raw)
                    .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
                let ox = a.flags.get("x").and_then(|v| *v);
                let oy = a.flags.get("y").and_then(|v| *v);
                let oz = a.flags.get("z").and_then(|v| *v);
                match (ox, oy, oz) {
                    (Some(x), Some(y), Some(z)) => {
                        script.origin = [x.parse()?, y.parse()?, z.parse()?];
                    }
                    (None, None, None) => {}
                    _ => return Err("--x, --y, and --z must all be provided together".into()),
                }
                if a.flags.contains_key("rotation") {
                    let add_rot = normalize_rotation(a.num("rotation", 0.0)?.round() as i32)?;
                    script.rotation = (script.rotation + add_rot).rem_euclid(360);
                }
                if let Some(m) = a.flags.get("mirror").and_then(|v| *v) {
                    script.mirror = parse_mirror(m)?;
                }
                let check_only = a.flags.contains_key("check");
                self.execute_build_script(name, script, check_only, reply)
            }
            "build-undo" => {
                self.require_world()?;
                let steps = words
                    .get(1)
                    .map_or(Ok(1usize), |s| s.parse::<usize>())
                    .map_err(|_| "steps must be a positive integer")?
                    .clamp(1, MAX_UNDO_DEPTH);
                self.execute_build_undo(steps, reply)
            }
            "blueprint-save" => {
                self.require_world()?;
                let a = parse_builder_flag_args(&words[1..]);
                let name = a
                    .pos
                    .first()
                    .copied()
                    .ok_or("blueprint-save NAME X1 Y1 Z1 X2 Y2 Z2")?;
                let path = blueprint_path(name)?;
                let int = |i: usize, what: &str| -> Result<i32> {
                    a.pos
                        .get(i)
                        .ok_or_else(|| format!("missing {what}"))?
                        .parse()
                        .map_err(|_| format!("{what} must be an integer").into())
                };
                let p = [int(1, "x1")?, int(2, "y1")?, int(3, "z1")?];
                let q = [int(4, "x2")?, int(5, "y2")?, int(6, "z2")?];
                let include_air = a.flags.contains_key("include-air");
                let lo = [0, 1, 2].map(|i| p[i].min(q[i]));
                let hi = [0, 1, 2].map(|i| p[i].max(q[i]));
                let vol = (0..3)
                    .map(|i| i64::from(hi[i] - lo[i] + 1))
                    .product::<i64>();
                if vol > MAX_BUILD_BLOCKS as i64 {
                    return Err(format!(
                        "blueprint box {vol} blocks exceeds limit of {MAX_BUILD_BLOCKS}"
                    )
                    .into());
                }
                let name_owned = name.to_owned();
                let bp = if let Some(server) = &self.integrated {
                    server
                        .call(move |g| {
                            g.in_owner_level(move |g| {
                                g.scan_blueprint(&name_owned, lo, hi, include_air)
                            })
                        })
                        .ok_or(super::integrated::NO_ANSWER)?
                } else {
                    self.scan_blueprint(&name_owned, lo, hi, include_air)
                };
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let bytes = serde_json::to_vec_pretty(&bp)?;
                std::fs::write(&path, bytes)?;
                let count = bp.blocks.len();
                let size = bp.size;
                self.builder.blueprints.insert(name.to_owned(), bp);
                Ok(Handled::Reply(json!({
                    "ok": true,
                    "name": name,
                    "size": size,
                    "blocks": count,
                    "path": path.display().to_string(),
                })))
            }
            "blueprint-place" => {
                self.require_world()?;
                let a = parse_builder_flag_args(&words[1..]);
                let name = a.pos.first().copied().ok_or("blueprint-place NAME X Y Z")?;
                let int = |i: usize, what: &str| -> Result<i32> {
                    a.pos
                        .get(i)
                        .ok_or_else(|| format!("missing {what}"))?
                        .parse()
                        .map_err(|_| format!("{what} must be an integer").into())
                };
                let origin = [int(1, "x")?, int(2, "y")?, int(3, "z")?];
                let rotation = normalize_rotation(a.num("rotation", 0.0)?.round() as i32)?;
                let mirror = match a.flags.get("mirror").and_then(|v| *v) {
                    Some(m) => parse_mirror(m)?,
                    None => MirrorMode::None,
                };
                let remap: HashMap<String, String> = match a.flags.get("remap").and_then(|v| *v) {
                    Some(raw) => serde_json::from_str(raw)
                        .map_err(|e| format!("invalid --remap JSON: {e}"))?,
                    None => HashMap::new(),
                };
                let ground_adapt = a.flags.contains_key("ground-adapt");
                let dry_run = a.flags.contains_key("dry-run");
                let bp = self.load_blueprint(name)?;
                self.execute_blueprint_place(
                    &bp,
                    origin,
                    rotation,
                    mirror,
                    &remap,
                    ground_adapt,
                    dry_run,
                    reply,
                )
            }
            "blueprint-list" => Ok(Handled::Reply(self.list_blueprints_json())),
            "blueprint-delete" => {
                let name = words.get(1).copied().ok_or("blueprint-delete NAME")?;
                let path = blueprint_path(name)?;
                let in_mem = self.builder.blueprints.remove(name).is_some();
                let on_disk = if path.is_file() {
                    std::fs::remove_file(&path)?;
                    true
                } else {
                    false
                };
                if !in_mem && !on_disk {
                    return Err(format!("unknown blueprint {name}").into());
                }
                Ok(Handled::Reply(json!({ "ok": true, "deleted": name })))
            }
            "photo" => {
                self.require_world()?;
                if self.renderer.is_none() {
                    return Err("no renderer yet (headless mode cannot take photos)".into());
                }
                if self.pending_screenshot.is_some() {
                    return Err("a screenshot is already pending".into());
                }
                let a = parse_builder_flag_args(&words[1..]);
                let out_path = a
                    .pos
                    .first()
                    .copied()
                    .ok_or("photo PATH [--box ... | --from ...]")?;
                let fov = a.num("fov", 70.0)? as f32;
                let show_hud = a.flags.contains_key("show-hud");

                let pose = if let Some(Some(box_str)) = a.flags.get("box") {
                    let (lo, hi) = parse_box_csv(box_str)?;
                    let view = match a.flags.get("view").and_then(|v| *v) {
                        Some(v) => PhotoView::parse(v)?,
                        None => PhotoView::IsoNe,
                    };
                    let distance = a.num("distance", 1.0)?;
                    compute_photo_pose(lo, hi, view, distance, fov)
                } else if let Some(Some(from_str)) = a.flags.get("from") {
                    let pos = parse_vec3_csv(from_str)?;
                    let (target, yaw, pitch) = if let Some(Some(tgt_str)) = a.flags.get("target") {
                        let tgt = parse_vec3_csv(tgt_str)?;
                        let (y, p) = yaw_pitch_to(pos, tgt);
                        (tgt, y, p)
                    } else {
                        let y = a.num("yaw", f64::from(self.yaw))? as f32;
                        let p = (a.num("pitch", f64::from(self.pitch))? as f32).clamp(-89.9, 89.9);
                        (pos, y, p)
                    };
                    builder::PhotoPose {
                        position: pos,
                        target,
                        yaw,
                        pitch,
                        fov: fov.clamp(20.0, 120.0),
                    }
                } else {
                    return Err("photo requires --box X1,Y1,Z1,X2,Y2,Z2 or --from X,Y,Z".into());
                };

                self.builder.photo_restore = Some(PhotoRestore {
                    prev_freecam: self.studio.freecam.clone(),
                    prev_hide_gui: self.ui.hide_gui,
                    prev_cave_culling: self.settings.horizon.cave_culling,
                });
                // The camera's place is far from the player's: what cave culling hid from the player's place
                // would be a hole in the photo. A photo draws every section in view.
                self.settings.horizon.cave_culling = false;
                self.studio.freecam.activate(
                    glam::DVec3::from_array(pose.position),
                    pose.yaw,
                    pose.pitch,
                    pose.fov,
                );
                self.ui.hide_gui = !show_hud;
                self.builder.photo_wait = Some((
                    horizon_client::gfx::ScreenshotRequest {
                        path: out_path.into(),
                        size: None,
                        scaled: false,
                        background: false,
                    },
                    PHOTO_FRAMES,
                ));
                self.pending_screenshot = Some(reply.clone());
                Ok(Handled::Deferred)
            }
            _ => Ok(Handled::No),
        }
    }

    fn load_blueprint(&mut self, name: &str) -> Result<Blueprint> {
        if let Some(bp) = self.builder.blueprints.get(name) {
            return Ok(bp.clone());
        }
        let path = blueprint_path(name)?;
        if !path.is_file() {
            return Err(format!("unknown blueprint {name}").into());
        }
        let text = std::fs::read_to_string(&path)?;
        let bp: Blueprint =
            serde_json::from_str(&text).map_err(|e| format!("corrupt blueprint {name}: {e}"))?;
        self.builder.blueprints.insert(name.to_owned(), bp.clone());
        Ok(bp)
    }

    fn list_blueprints_json(&mut self) -> Value {
        let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
        for (name, bp) in &self.builder.blueprints {
            by_name.insert(
                name.clone(),
                json!({ "name": name, "size": bp.size, "blocks": bp.blocks.len() }),
            );
        }
        let dir = blueprints_dir();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e == "json")
                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                    && !by_name.contains_key(stem)
                    && let Ok(text) = std::fs::read_to_string(&p)
                    && let Ok(bp) = serde_json::from_str::<Blueprint>(&text)
                {
                    by_name.insert(
                        stem.to_owned(),
                        json!({ "name": stem, "size": bp.size, "blocks": bp.blocks.len() }),
                    );
                }
            }
        }
        json!({ "blueprints": by_name.into_values().collect::<Vec<_>>() })
    }

    fn list_scripts_json(&self) -> Value {
        let dir = scripts_dir();
        let mut scripts = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect();
            paths.sort();
            for p in paths {
                let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                match std::fs::read_to_string(&p) {
                    Ok(raw) => match parse_build_script(&raw) {
                        Ok(s) => scripts.push(json!({
                            "name": stem,
                            "description": s.description,
                            "steps": s.steps.len(),
                            "valid": true,
                        })),
                        Err(err) => scripts.push(json!({
                            "name": stem,
                            "valid": false,
                            "error": err,
                        })),
                    },
                    Err(e) => scripts.push(json!({
                        "name": stem,
                        "valid": false,
                        "error": e.to_string(),
                    })),
                }
            }
        }
        json!({ "dir": dir.display().to_string(), "scripts": scripts })
    }

    fn scan_blueprint(
        &self,
        name: &str,
        lo: [i32; 3],
        hi: [i32; 3],
        include_air: bool,
    ) -> Blueprint {
        let size = [hi[0] - lo[0] + 1, hi[1] - lo[1] + 1, hi[2] - lo[2] + 1];
        let mut palette = Vec::new();
        let mut idx_map: HashMap<String, i32> = HashMap::new();
        let mut blocks = Vec::new();
        let facts = self.res.facts();
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                for x in lo[0]..=hi[0] {
                    if !self.world.chunks.contains_key(&(x >> 4, z >> 4)) {
                        continue;
                    }
                    let state = self.world.block(x, y, z);
                    if !include_air && facts.is_air(state) {
                        continue;
                    }
                    let s = self.state_text(state);
                    let idx = if let Some(&id) = idx_map.get(&s) {
                        id
                    } else {
                        let id = palette.len() as i32;
                        palette.push(s.clone());
                        idx_map.insert(s, id);
                        id
                    };
                    blocks.push([x - lo[0], y - lo[1], z - lo[2], idx]);
                }
            }
        }
        Blueprint {
            name: name.to_owned(),
            size,
            palette,
            blocks,
        }
    }

    fn terrain_map_json(&self, lo: [i32; 2], hi: [i32; 2], step: i32) -> Value {
        let facts = self.res.facts();
        let bottom = self.world.bottom_y();
        let mut palette = Vec::new();
        let mut idx_map: HashMap<String, usize> = HashMap::new();
        let mut heights = Vec::new();
        let mut surface = Vec::new();
        let mut water = Vec::new();
        let mut min_y: Option<i32> = None;
        let mut max_y: Option<i32> = None;
        let mut width = 0usize;
        let mut depth = 0usize;

        let mut z = lo[1];
        while z <= hi[1] {
            depth += 1;
            let mut row_w = 0usize;
            let mut x = lo[0];
            while x <= hi[0] {
                row_w += 1;
                if !self.world.chunks.contains_key(&(x >> 4, z >> 4)) {
                    heights.push(Value::Null);
                    surface.push(Value::Null);
                    water.push(false);
                } else {
                    let top_above = self.world.world_surface(x, z, |s| facts.is_air(s));
                    let sy = (top_above - 1).max(bottom);
                    let state = self.world.block(x, sy, z);
                    let f = facts.get(state);
                    let name = f.name.to_string();
                    let p_idx = if let Some(&id) = idx_map.get(&name) {
                        id
                    } else {
                        let id = palette.len();
                        palette.push(name);
                        idx_map.insert(palette[id].clone(), id);
                        id
                    };
                    heights.push(json!(sy));
                    surface.push(json!(p_idx));
                    water.push(f.fluid_level > 0);
                    min_y = Some(min_y.map_or(sy, |m| m.min(sy)));
                    max_y = Some(max_y.map_or(sy, |m| m.max(sy)));
                }
                x += step;
            }
            width = row_w;
            z += step;
        }

        json!({
            "from": lo,
            "to": hi,
            "step": step,
            "width": width,
            "depth": depth,
            "palette": palette,
            "heights": heights,
            "surface": surface,
            "water": water,
            "min_y": min_y,
            "max_y": max_y,
        })
    }

    fn search_blocks_json(&self, query: &str, tag: Option<&str>, limit: usize) -> Value {
        let q = query.trim().to_ascii_lowercase();
        let match_all = q == "*" || q.is_empty();
        let tag_members: Option<&std::collections::HashSet<String>> = tag.and_then(|t| {
            let norm = normalize_block_name(t.trim_start_matches('#'));
            self.res.items().block_tags.get(&norm)
        });
        if tag.is_some() && tag_members.is_none() {
            return json!({ "query": query, "tag": tag, "count": 0, "blocks": [] });
        }

        let registry = self.pack.assets.registry;
        let items = self.res.items();
        let mut by_block: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
        for i in 0..registry.len() {
            let Some(state) = registry.state(BlockStateId(i as u32)) else {
                continue;
            };
            if !match_all && !state.name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            if let Some(members) = tag_members
                && !members.contains(&state.name)
            {
                continue;
            }
            if !by_block.contains_key(&state.name) && by_block.len() >= limit {
                continue;
            }
            let props = by_block.entry(state.name.clone()).or_default();
            for (k, v) in &state.properties {
                props.entry(k.clone()).or_default().insert(v.clone());
            }
        }

        let list: Vec<Value> = by_block
            .into_iter()
            .map(|(name, props)| {
                let item = items.block_items.get(&name).cloned().or_else(|| {
                    items
                        .items
                        .contains_key(name.as_str())
                        .then(|| name.clone())
                });
                let props_json: BTreeMap<String, Vec<String>> = props
                    .into_iter()
                    .map(|(k, vals)| (k, vals.into_iter().collect()))
                    .collect();
                json!({
                    "block": name,
                    "item": item,
                    "properties": props_json,
                })
            })
            .collect();

        json!({
            "query": query,
            "tag": tag,
            "count": list.len(),
            "blocks": list,
        })
    }

    fn build_inventory_counts(&self) -> BTreeMap<String, i64> {
        let mut out = BTreeMap::new();
        for stack in self
            .inventory
            .iter()
            .chain(std::iter::once(&self.offhand))
            .flatten()
        {
            *out.entry((*stack.item).to_owned()).or_insert(0) += i64::from(stack.count);
        }
        out
    }

    fn block_to_item_id(&self, block_name: &str) -> Option<String> {
        let items = self.res.items();
        items.block_items.get(block_name).cloned().or_else(|| {
            items
                .items
                .contains_key(block_name)
                .then(|| block_name.to_owned())
        })
    }

    pub(in crate::game) fn surface_y_at(&self, x: i32, z: i32) -> Option<i32> {
        if !self.world.chunks.contains_key(&(x >> 4, z >> 4)) {
            return None;
        }
        let facts = self.res.facts();
        let top_above = self.world.world_surface(x, z, |s| facts.is_air(s));
        Some((top_above - 1).max(self.world.bottom_y()))
    }

    fn resolve_transformed_state(
        &self,
        raw: &str,
        transforms_chain: &[(MirrorMode, i32)],
    ) -> Result<(BlockStateId, String, String, bool)> {
        let parsed = parse_state(raw)?;
        let mut state = self.pack.assets.registry.resolve(&parsed)?;
        if let Some(transforms) = self.state_transforms() {
            for &(mirror, rot) in transforms_chain {
                if mirror != MirrorMode::None {
                    state = transforms.mirror(state, to_structure_mirror(mirror));
                }
                if rot != 0 {
                    state = transforms.rotate(state, to_structure_rotation(rot));
                }
            }
        }
        let state_str = self.state_text(state);
        let facts = self.res.facts();
        let name = facts.get(state).name.to_string();
        let is_air = facts.is_air(state);
        Ok((state, state_str, name, is_air))
    }

    fn filter_matches(&self, current: BlockStateId, intent: &VoxelIntent) -> bool {
        let facts = self.res.facts();
        match intent.filter {
            FilterMode::All => true,
            FilterMode::Keep => facts.is_air(current),
            FilterMode::Replace => match intent.replace.as_deref() {
                None => !facts.is_air(current),
                Some(pat) => {
                    if let Some(tag) = pat.strip_prefix('#') {
                        let norm = normalize_block_name(tag);
                        self.res
                            .items()
                            .block_tags
                            .get(&norm)
                            .is_some_and(|set| set.contains(&*facts.get(current).name))
                    } else {
                        let norm = normalize_block_name(pat);
                        *facts.get(current).name == *norm
                    }
                }
            },
        }
    }

    fn prepare_from_staged(
        &self,
        staged: BTreeMap<[i32; 3], StagedIntent>,
        creative: bool,
        inv_counts: &BTreeMap<String, i64>,
    ) -> Result<(
        Vec<ResolvedPlacement>,
        UndoEntry,
        usize,
        BTreeMap<String, u32>,
    )> {
        let bottom = self.world.bottom_y();
        let top = self.world.top_y();
        let facts = self.res.facts();
        let mut placements = Vec::new();
        let mut previous = Vec::new();
        let mut skipped_unloaded = 0usize;
        let mut state_cache: HashMap<
            (String, Vec<(MirrorMode, i32)>),
            (BlockStateId, String, String, bool),
        > = HashMap::new();

        for (pos, entry) in staged {
            if pos[1] < bottom
                || pos[1] >= top
                || !self.world.chunks.contains_key(&(pos[0] >> 4, pos[2] >> 4))
            {
                skipped_unloaded += 1;
                continue;
            }
            let current = self.world.block(pos[0], pos[1], pos[2]);
            if !self.filter_matches(current, &entry.intent) {
                continue;
            }
            let key = (entry.intent.block.clone(), entry.transforms.clone());
            let resolved = if let Some(hit) = state_cache.get(&key) {
                hit.clone()
            } else {
                let r = self.resolve_transformed_state(&entry.intent.block, &entry.transforms)?;
                state_cache.insert(key, r.clone());
                r
            };
            if current == resolved.0 {
                continue;
            }
            previous.push((pos, self.state_text(current)));
            placements.push(ResolvedPlacement {
                pos,
                target_state: resolved.0,
                target_state_str: resolved.1,
                target_block_name: resolved.2,
                target_is_air: resolved.3,
            });
        }

        let mut consumed = BTreeMap::new();
        if !creative {
            let plan = plan_survival_costs(
                placements
                    .iter()
                    .map(|p| (p.pos, p.target_block_name.as_str(), p.target_is_air)),
                &|pos| {
                    let cur = self.world.block(pos[0], pos[1], pos[2]);
                    facts.is_air(cur) || facts.get(cur).replaceable
                },
                &|b| self.block_to_item_id(b),
                inv_counts,
            )?;
            if plan.blocked_solid > 0 {
                return Err(format!(
                    "survival mode cannot overwrite {} existing solid block(s); use filter=\"keep\" or switch to creative",
                    plan.blocked_solid
                )
                .into());
            }
            if !plan.missing.is_empty() {
                let details: Vec<String> = plan
                    .missing
                    .iter()
                    .map(|(item, (need, have))| format!("{item}: need {need}, have {have}"))
                    .collect();
                return Err(
                    format!("insufficient items in inventory ({})", details.join("; ")).into(),
                );
            }
            consumed = plan.needed;
        }

        let undo = UndoEntry {
            previous,
            consumed: consumed.clone(),
        };
        Ok((placements, undo, skipped_unloaded, consumed))
    }

    fn validate_and_stage_script(
        &self,
        script: &BuildScript,
        blueprints: &HashMap<String, std::result::Result<Blueprint, String>>,
        creative: bool,
    ) -> (BTreeMap<[i32; 3], StagedIntent>, Vec<Value>) {
        let mut staged: BTreeMap<[i32; 3], StagedIntent> = BTreeMap::new();
        let mut errors: Vec<Value> = Vec::new();
        let script_rot = normalize_rotation(script.rotation).unwrap_or(0);
        let script_mirror = script.mirror;
        let script_origin = script.origin;

        for (idx, step) in script.steps.iter().enumerate() {
            let step_err = |msg: String| {
                json!({
                    "step": idx,
                    "label": step.label(),
                    "error": msg,
                })
            };

            match step {
                ScriptStep::Op(op) => {
                    let req = BuildRequest {
                        origin: [0, 0, 0],
                        rotation: 0,
                        mirror: MirrorMode::None,
                        seed: script.seed.wrapping_add(idx as u64 * 1009),
                        dry_run: false,
                        ops: vec![op.clone()],
                    };
                    if !creative && requires_creative(&req) {
                        errors.push(step_err(
                            "flatten/smooth terraforming requires creative mode".into(),
                        ));
                        continue;
                    }
                    let intents = match builder::rasterize(
                        &req,
                        &|wx, wz| self.surface_y_at(wx, wz),
                        MAX_BUILD_BLOCKS,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            errors.push(step_err(e));
                            continue;
                        }
                    };
                    let mut bad_blocks = BTreeSet::new();
                    for (lp, intent) in intents {
                        if let Err(e) = self.resolve_transformed_state(
                            &intent.block,
                            &[(script_mirror, script_rot)],
                        ) {
                            bad_blocks.insert(format!("{}: {e}", intent.block));
                            continue;
                        }
                        let tp = transform_local(lp, script_mirror, script_rot);
                        let wp = [
                            script_origin[0] + tp[0],
                            script_origin[1] + tp[1],
                            script_origin[2] + tp[2],
                        ];
                        if !staged.contains_key(&wp) && staged.len() >= MAX_BUILD_BLOCKS {
                            errors.push(step_err(format!(
                                "script exceeds {MAX_BUILD_BLOCKS} block limit"
                            )));
                            break;
                        }
                        staged.insert(
                            wp,
                            StagedIntent {
                                intent,
                                transforms: vec![(script_mirror, script_rot)],
                            },
                        );
                    }
                    for b in bad_blocks {
                        errors.push(step_err(b));
                    }
                }
                ScriptStep::Batch {
                    origin,
                    rotation,
                    mirror,
                    seed,
                    ops,
                    ..
                } => {
                    let step_rot = match normalize_rotation(*rotation) {
                        Ok(r) => r,
                        Err(e) => {
                            errors.push(step_err(e));
                            continue;
                        }
                    };
                    let req = BuildRequest {
                        origin: *origin,
                        rotation: step_rot,
                        mirror: *mirror,
                        seed: seed.unwrap_or(script.seed.wrapping_add(idx as u64 * 1009)),
                        dry_run: false,
                        ops: ops.clone(),
                    };
                    if !creative && requires_creative(&req) {
                        errors.push(step_err(
                            "flatten/smooth terraforming requires creative mode".into(),
                        ));
                        continue;
                    }
                    let intents = match builder::rasterize(
                        &req,
                        &|wx, wz| self.surface_y_at(wx, wz),
                        MAX_BUILD_BLOCKS,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            errors.push(step_err(e));
                            continue;
                        }
                    };
                    let chain = vec![(*mirror, step_rot), (script_mirror, script_rot)];
                    let mut bad_blocks = BTreeSet::new();
                    for (lp, intent) in intents {
                        if let Err(e) = self.resolve_transformed_state(&intent.block, &chain) {
                            bad_blocks.insert(format!("{}: {e}", intent.block));
                            continue;
                        }
                        let tp = transform_local(lp, script_mirror, script_rot);
                        let wp = [
                            script_origin[0] + tp[0],
                            script_origin[1] + tp[1],
                            script_origin[2] + tp[2],
                        ];
                        if !staged.contains_key(&wp) && staged.len() >= MAX_BUILD_BLOCKS {
                            errors.push(step_err(format!(
                                "script exceeds {MAX_BUILD_BLOCKS} block limit"
                            )));
                            break;
                        }
                        staged.insert(
                            wp,
                            StagedIntent {
                                intent,
                                transforms: chain.clone(),
                            },
                        );
                    }
                    for b in bad_blocks {
                        errors.push(step_err(b));
                    }
                }
                ScriptStep::Blueprint {
                    blueprint,
                    pos,
                    rotation,
                    mirror,
                    remap,
                    ground_adapt,
                    ..
                } => {
                    let step_rot = match normalize_rotation(*rotation) {
                        Ok(r) => r,
                        Err(e) => {
                            errors.push(step_err(e));
                            continue;
                        }
                    };
                    let bp = match blueprints.get(blueprint) {
                        Some(Ok(bp)) => bp,
                        Some(Err(e)) => {
                            errors.push(step_err(e.clone()));
                            continue;
                        }
                        None => {
                            errors.push(step_err(format!("unknown blueprint {blueprint}")));
                            continue;
                        }
                    };
                    let bp_intents = match self.blueprint_to_intents(
                        bp,
                        *pos,
                        step_rot,
                        *mirror,
                        remap,
                        *ground_adapt,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            errors.push(step_err(e.to_string()));
                            continue;
                        }
                    };
                    let chain = vec![(*mirror, step_rot), (script_mirror, script_rot)];
                    let mut bad_blocks = BTreeSet::new();
                    for (lp, intent) in bp_intents {
                        if let Err(e) = self.resolve_transformed_state(&intent.block, &chain) {
                            bad_blocks.insert(format!("{}: {e}", intent.block));
                            continue;
                        }
                        let tp = transform_local(lp, script_mirror, script_rot);
                        let wp = [
                            script_origin[0] + tp[0],
                            script_origin[1] + tp[1],
                            script_origin[2] + tp[2],
                        ];
                        if !staged.contains_key(&wp) && staged.len() >= MAX_BUILD_BLOCKS {
                            errors.push(step_err(format!(
                                "script exceeds {MAX_BUILD_BLOCKS} block limit"
                            )));
                            break;
                        }
                        staged.insert(
                            wp,
                            StagedIntent {
                                intent,
                                transforms: chain.clone(),
                            },
                        );
                    }
                    for b in bad_blocks {
                        errors.push(step_err(b));
                    }
                }
            }
        }
        (staged, errors)
    }

    fn execute_build_request(
        &mut self,
        req: BuildRequest,
        reply: &Sender<String>,
    ) -> Result<Handled> {
        let creative = self.creative;
        let dry_run = req.dry_run;
        let mirror = req.mirror;
        let rotation = normalize_rotation(req.rotation)?;
        let inv_counts = self.build_inventory_counts();

        if let Some(server) = &self.integrated {
            let req_clone = req.clone();
            let inv_clone = inv_counts.clone();
            let result = server
                .call(move |g| {
                    g.in_owner_level(
                        move |g| -> std::result::Result<(Value, Option<UndoEntry>), String> {
                            let intents = builder::rasterize(
                                &req_clone,
                                &|x, z| g.surface_y_at(x, z),
                                MAX_BUILD_BLOCKS,
                            )?;
                            let staged: BTreeMap<[i32; 3], StagedIntent> = intents
                                .into_iter()
                                .map(|(p, intent)| {
                                    (
                                        p,
                                        StagedIntent {
                                            intent,
                                            transforms: vec![(mirror, rotation)],
                                        },
                                    )
                                })
                                .collect();
                            let (placements, undo, skipped_unloaded, consumed) = g
                                .prepare_from_staged(staged, creative, &inv_clone)
                                .map_err(|e| e.to_string())?;
                            let bounds = compute_bounds(placements.iter().map(|p| p.pos));
                            let placed = placements.len();
                            if dry_run {
                                let cmd_map: BTreeMap<[i32; 3], String> = placements
                                    .iter()
                                    .map(|p| (p.pos, p.target_state_str.clone()))
                                    .collect();
                                let est = compress_to_commands(&cmd_map).len();
                                return Ok((
                                    json!({
                                        "ok": true,
                                        "dry_run": true,
                                        "mode": if creative { "creative" } else { "survival" },
                                        "blocks": placed,
                                        "skipped_unloaded": skipped_unloaded,
                                        "bounds": bounds,
                                        "items_needed": consumed,
                                        "commands_estimated": est,
                                    }),
                                    None,
                                ));
                            }
                            for p in &placements {
                                g.put_block(p.pos, p.target_state)
                                    .map_err(|e| e.to_string())?;
                            }
                            if !creative {
                                for (item, &count) in &consumed {
                                    if count > 0 {
                                        g.owner_console_command(&format!(
                                            "clear @s {item} {count}"
                                        ));
                                    }
                                }
                            }
                            Ok((
                                json!({
                                    "ok": true,
                                    "mode": if creative { "creative" } else { "survival" },
                                    "placed": placed,
                                    "skipped_unloaded": skipped_unloaded,
                                    "bounds": bounds,
                                    "consumed": consumed,
                                }),
                                Some(undo),
                            ))
                        },
                    )
                })
                .ok_or(super::integrated::NO_ANSWER)?
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

            let (mut summary, undo) = result;
            if let Some(entry) = undo {
                self.push_undo(entry);
                summary["undo_depth"] = json!(self.builder.undo_stack.len());
            }
            return Ok(Handled::Reply(summary));
        }

        let intents = builder::rasterize(&req, &|x, z| self.surface_y_at(x, z), MAX_BUILD_BLOCKS)?;
        let staged: BTreeMap<[i32; 3], StagedIntent> = intents
            .into_iter()
            .map(|(p, intent)| {
                (
                    p,
                    StagedIntent {
                        intent,
                        transforms: vec![(mirror, rotation)],
                    },
                )
            })
            .collect();
        let (placements, undo, skipped_unloaded, consumed) =
            self.prepare_from_staged(staged, creative, &inv_counts)?;
        self.apply_client_or_remote(
            placements,
            undo,
            skipped_unloaded,
            consumed,
            dry_run,
            creative,
            reply,
        )
    }

    fn execute_build_script(
        &mut self,
        script_name: &str,
        script: BuildScript,
        check_only: bool,
        reply: &Sender<String>,
    ) -> Result<Handled> {
        let mut needed_bps = Vec::new();
        collect_script_blueprints(&script, &mut needed_bps);
        let mut blueprints = HashMap::new();
        for bp_name in needed_bps {
            let res = self.load_blueprint(&bp_name).map_err(|e| e.to_string());
            blueprints.insert(bp_name, res);
        }

        let creative = self.creative;
        let inv_counts = self.build_inventory_counts();
        let steps_count = script.steps.len();
        let name_owned = script_name.to_owned();

        if let Some(server) = &self.integrated {
            let result = server
                .call(move |g| {
                    g.in_owner_level(move |g| -> std::result::Result<(Value, Option<UndoEntry>), String> {
                        let (staged, mut step_errors) =
                            g.validate_and_stage_script(&script, &blueprints, creative);
                        if !step_errors.is_empty() {
                            return Err(json!({
                                "error": format!("script '{name_owned}' failed pre-flight validation ({} error(s))", step_errors.len()),
                                "valid": false,
                                "script": name_owned,
                                "steps": steps_count,
                                "errors": step_errors,
                            })
                            .to_string());
                        }
                        let (placements, undo, skipped_unloaded, consumed) = match g
                            .prepare_from_staged(staged, creative, &inv_counts)
                        {
                            Ok(v) => v,
                            Err(e) => {
                                step_errors.push(json!({ "step": null, "label": null, "error": e.to_string() }));
                                return Err(json!({
                                    "error": e.to_string(),
                                    "valid": false,
                                    "script": name_owned,
                                    "steps": steps_count,
                                    "errors": step_errors,
                                })
                                .to_string());
                            }
                        };
                        let bounds = compute_bounds(placements.iter().map(|p| p.pos));
                        let placed = placements.len();
                        if check_only {
                            let cmd_map: BTreeMap<[i32; 3], String> = placements
                                .iter()
                                .map(|p| (p.pos, p.target_state_str.clone()))
                                .collect();
                            let est = compress_to_commands(&cmd_map).len();
                            return Ok((
                                json!({
                                    "ok": true,
                                    "valid": true,
                                    "dry_run": true,
                                    "script": name_owned,
                                    "steps": steps_count,
                                    "mode": if creative { "creative" } else { "survival" },
                                    "blocks": placed,
                                    "skipped_unloaded": skipped_unloaded,
                                    "bounds": bounds,
                                    "items_needed": consumed,
                                    "commands_estimated": est,
                                }),
                                None,
                            ));
                        }
                        for p in &placements {
                            g.put_block(p.pos, p.target_state).map_err(|e| e.to_string())?;
                        }
                        if !creative {
                            for (item, &count) in &consumed {
                                if count > 0 {
                                    g.owner_console_command(&format!("clear @s {item} {count}"));
                                }
                            }
                        }
                        Ok((
                            json!({
                                "ok": true,
                                "valid": true,
                                "script": name_owned,
                                "steps": steps_count,
                                "mode": if creative { "creative" } else { "survival" },
                                "placed": placed,
                                "skipped_unloaded": skipped_unloaded,
                                "bounds": bounds,
                                "consumed": consumed,
                            }),
                            Some(undo),
                        ))
                    })
                })
                .ok_or(super::integrated::NO_ANSWER)?
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

            let (mut summary, undo) = result;
            if let Some(entry) = undo {
                self.push_undo(entry);
                summary["undo_depth"] = json!(self.builder.undo_stack.len());
            }
            return Ok(Handled::Reply(summary));
        }

        let (staged, step_errors) = self.validate_and_stage_script(&script, &blueprints, creative);
        if !step_errors.is_empty() {
            return Err(format!(
                "script '{script_name}' failed pre-flight validation: {}",
                serde_json::to_string(&step_errors).unwrap_or_default()
            )
            .into());
        }
        let (placements, undo, skipped_unloaded, consumed) =
            self.prepare_from_staged(staged, creative, &inv_counts)?;
        self.apply_client_or_remote(
            placements,
            undo,
            skipped_unloaded,
            consumed,
            check_only,
            creative,
            reply,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_blueprint_place(
        &mut self,
        bp: &Blueprint,
        origin: [i32; 3],
        rotation: i32,
        mirror: MirrorMode,
        remap: &HashMap<String, String>,
        ground_adapt: bool,
        dry_run: bool,
        reply: &Sender<String>,
    ) -> Result<Handled> {
        let creative = self.creative;
        let inv_counts = self.build_inventory_counts();
        let inv_clone = inv_counts.clone();
        let bp_clone = bp.clone();
        let remap_clone = remap.clone();

        if let Some(server) = &self.integrated {
            let result = server
                .call(move |g| {
                    g.in_owner_level(
                        move |g| -> std::result::Result<(Value, Option<UndoEntry>), String> {
                            let intents = g
                                .blueprint_to_intents(
                                    &bp_clone,
                                    origin,
                                    rotation,
                                    mirror,
                                    &remap_clone,
                                    ground_adapt,
                                )
                                .map_err(|e| e.to_string())?;
                            let staged: BTreeMap<[i32; 3], StagedIntent> = intents
                                .into_iter()
                                .map(|(p, intent)| {
                                    (
                                        p,
                                        StagedIntent {
                                            intent,
                                            transforms: vec![(mirror, rotation)],
                                        },
                                    )
                                })
                                .collect();
                            let (placements, undo, skipped_unloaded, consumed) = g
                                .prepare_from_staged(staged, creative, &inv_clone)
                                .map_err(|e| e.to_string())?;
                            let bounds = compute_bounds(placements.iter().map(|p| p.pos));
                            let placed = placements.len();
                            if dry_run {
                                let cmd_map: BTreeMap<[i32; 3], String> = placements
                                    .iter()
                                    .map(|p| (p.pos, p.target_state_str.clone()))
                                    .collect();
                                let est = compress_to_commands(&cmd_map).len();
                                return Ok((
                                    json!({
                                        "ok": true,
                                        "dry_run": true,
                                        "blueprint": bp_clone.name,
                                        "mode": if creative { "creative" } else { "survival" },
                                        "blocks": placed,
                                        "skipped_unloaded": skipped_unloaded,
                                        "bounds": bounds,
                                        "items_needed": consumed,
                                        "commands_estimated": est,
                                    }),
                                    None,
                                ));
                            }
                            for p in &placements {
                                g.put_block(p.pos, p.target_state)
                                    .map_err(|e| e.to_string())?;
                            }
                            if !creative {
                                for (item, &count) in &consumed {
                                    if count > 0 {
                                        g.owner_console_command(&format!(
                                            "clear @s {item} {count}"
                                        ));
                                    }
                                }
                            }
                            Ok((
                                json!({
                                    "ok": true,
                                    "blueprint": bp_clone.name,
                                    "mode": if creative { "creative" } else { "survival" },
                                    "placed": placed,
                                    "skipped_unloaded": skipped_unloaded,
                                    "bounds": bounds,
                                    "consumed": consumed,
                                }),
                                Some(undo),
                            ))
                        },
                    )
                })
                .ok_or(super::integrated::NO_ANSWER)?
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

            let (mut summary, undo) = result;
            if let Some(entry) = undo {
                self.push_undo(entry);
                summary["undo_depth"] = json!(self.builder.undo_stack.len());
            }
            return Ok(Handled::Reply(summary));
        }

        let intents =
            self.blueprint_to_intents(bp, origin, rotation, mirror, remap, ground_adapt)?;
        let staged: BTreeMap<[i32; 3], StagedIntent> = intents
            .into_iter()
            .map(|(p, intent)| {
                (
                    p,
                    StagedIntent {
                        intent,
                        transforms: vec![(mirror, rotation)],
                    },
                )
            })
            .collect();
        let (placements, undo, skipped_unloaded, consumed) =
            self.prepare_from_staged(staged, creative, &inv_counts)?;
        self.apply_client_or_remote(
            placements,
            undo,
            skipped_unloaded,
            consumed,
            dry_run,
            creative,
            reply,
        )
    }

    fn blueprint_to_intents(
        &self,
        bp: &Blueprint,
        origin: [i32; 3],
        rotation: i32,
        mirror: MirrorMode,
        remap: &HashMap<String, String>,
        ground_adapt: bool,
    ) -> Result<BTreeMap<[i32; 3], VoxelIntent>> {
        let mut intents = BTreeMap::new();
        let mut lowest_per_col: BTreeMap<[i32; 2], (i32, String)> = BTreeMap::new();
        for &[dx, dy, dz, pal_idx] in &bp.blocks {
            let Some(raw) = bp.palette.get(pal_idx as usize) else {
                continue;
            };
            let remapped = remap_block_state(raw, remap);
            let tp = transform_blueprint_pos([dx, dy, dz], bp.size, mirror, rotation);
            let wp = [origin[0] + tp[0], origin[1] + tp[1], origin[2] + tp[2]];
            if intents.len() >= MAX_BUILD_BLOCKS {
                return Err(format!("blueprint exceeds {MAX_BUILD_BLOCKS} block limit").into());
            }
            intents.insert(
                wp,
                VoxelIntent {
                    block: remapped.clone(),
                    filter: FilterMode::All,
                    replace: None,
                },
            );
            let col = [wp[0], wp[2]];
            match lowest_per_col.get(&col) {
                Some((prev_y, _)) if *prev_y <= wp[1] => {}
                _ => {
                    lowest_per_col.insert(col, (wp[1], remapped));
                }
            }
        }
        if ground_adapt {
            let facts = self.res.facts();
            let bottom = self.world.bottom_y();
            for ([wx, wz], (min_y, block)) in lowest_per_col {
                if let Ok(parsed) = parse_state(&block)
                    && let Ok(sid) = self.pack.assets.registry.resolve(&parsed)
                {
                    let f = facts.get(sid);
                    if facts.is_air(sid) || f.fluid_level > 0 || f.replaceable {
                        continue;
                    }
                }
                for step in 1..=MAX_GROUND_ADAPT_DEPTH {
                    let y = min_y - step;
                    if y < bottom || !self.world.chunks.contains_key(&(wx >> 4, wz >> 4)) {
                        break;
                    }
                    let cur = self.world.block(wx, y, wz);
                    if !facts.is_air(cur)
                        && facts.get(cur).fluid_level == 0
                        && !facts.get(cur).replaceable
                    {
                        break;
                    }
                    if intents.len() >= MAX_BUILD_BLOCKS {
                        break;
                    }
                    intents.entry([wx, y, wz]).or_insert(VoxelIntent {
                        block: block.clone(),
                        filter: FilterMode::All,
                        replace: None,
                    });
                }
            }
        }
        Ok(intents)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_client_or_remote(
        &mut self,
        placements: Vec<ResolvedPlacement>,
        undo: UndoEntry,
        skipped_unloaded: usize,
        consumed: BTreeMap<String, u32>,
        dry_run: bool,
        creative: bool,
        reply: &Sender<String>,
    ) -> Result<Handled> {
        let bounds = compute_bounds(placements.iter().map(|p| p.pos));
        let placed = placements.len();
        let cmd_map: BTreeMap<[i32; 3], String> = placements
            .iter()
            .map(|p| (p.pos, p.target_state_str.clone()))
            .collect();
        let block_cmds = compress_to_commands(&cmd_map);

        if dry_run {
            return Ok(Handled::Reply(json!({
                "ok": true,
                "dry_run": true,
                "mode": if creative { "creative" } else { "survival" },
                "blocks": placed,
                "skipped_unloaded": skipped_unloaded,
                "bounds": bounds,
                "items_needed": consumed,
                "commands_estimated": block_cmds.len(),
            })));
        }

        if self.remote.is_some() {
            if self.builder.remote_job.is_some() {
                return Err("another remote build is already running; wait or run stop".into());
            }
            let mut commands = VecDeque::new();
            if !creative {
                for (item, &count) in &consumed {
                    if count > 0 {
                        commands.push_back(format!("/clear @s {item} {count}"));
                    }
                }
            }
            for c in block_cmds {
                commands.push_back(c);
            }
            let total = commands.len();
            self.push_undo(undo);
            let summary = json!({
                "ok": true,
                "remote": true,
                "mode": if creative { "creative" } else { "survival" },
                "placed": placed,
                "skipped_unloaded": skipped_unloaded,
                "bounds": bounds,
                "consumed": consumed,
                "commands_sent": total,
                "undo_depth": self.builder.undo_stack.len(),
            });
            if total == 0 {
                return Ok(Handled::Reply(summary));
            }
            self.builder.remote_job = Some(RemoteBuildJob {
                commands,
                sent: 0,
                total,
                last_tick: self.ticks,
                baseline_chat: self.ui.chat.recent_lines(6),
                reply: reply.clone(),
                summary,
            });
            return Ok(Handled::Deferred);
        }

        for p in &placements {
            self.put_block(p.pos, p.target_state)?;
        }
        if !creative {
            self.deduct_local_inventory(&consumed);
        }
        self.push_undo(undo);
        Ok(Handled::Reply(json!({
            "ok": true,
            "mode": if creative { "creative" } else { "survival" },
            "placed": placed,
            "skipped_unloaded": skipped_unloaded,
            "bounds": bounds,
            "consumed": consumed,
            "undo_depth": self.builder.undo_stack.len(),
        })))
    }

    /// A dedicated server's `build` (`POST /api/v1/world/build`): the game's own build, run in the level
    /// this game is in (the console's, the overworld), as an operator. The ground under roads and
    /// terraforming is read, stairs and doors turn with a rotated build, and the blocks it replaced go on
    /// this server's undo stack ([`Self::pop_undo`], [`merge_undo`]).
    /// The chunks the last `steps` builds changed, `(x0, z0)..=(x1, z1)`; None with nothing to undo.
    pub(in crate::game) fn undo_area(&self, steps: usize) -> Option<((i32, i32), (i32, i32))> {
        let mut area: Option<((i32, i32), (i32, i32))> = None;
        for entry in self.builder.undo_stack.iter().rev().take(steps.max(1)) {
            for (pos, _) in &entry.previous {
                let (cx, cz) = (pos[0] >> 4, pos[2] >> 4);
                area = Some(match area {
                    None => ((cx, cz), (cx, cz)),
                    Some(((x0, z0), (x1, z1))) => {
                        ((x0.min(cx), z0.min(cz)), (x1.max(cx), z1.max(cz)))
                    }
                });
            }
        }
        area
    }

    /// A dedicated server's undo: the last `steps` builds come off the stack now, newest first (moves, no
    /// copies); [`merge_undo`] makes them a [`ServerApply`] off the tick, their blocks going back over ticks.
    pub(in crate::game) fn pop_undo(
        &mut self,
        steps: usize,
    ) -> std::result::Result<Vec<Vec<([i32; 3], String)>>, String> {
        if self.builder.undo_stack.is_empty() {
            return Err("nothing to undo".into());
        }
        let mut popped = Vec::new();
        for _ in 0..steps.max(1) {
            let Some(entry) = self.builder.undo_stack.pop() else {
                break;
            };
            popped.push(entry.previous);
        }
        Ok(popped)
    }

    /// Applies `work` until it is done or `until` passes, at least [`SLICE`] items: true once done. A build
    /// reads what is there just before it places (as one that placed at once would have read it), so a
    /// block the slices before changed counts as it is now.
    pub(in crate::game) fn apply_server_slice(
        &mut self,
        work: &mut ServerApply,
        until: std::time::Instant,
    ) -> std::result::Result<bool, String> {
        loop {
            if work.left.is_empty() {
                return Ok(true);
            }
            let take = if work.updates { SLICE } else { FAST_SLICE }.min(work.left.len());
            let mut staged = BTreeMap::new();
            let mut restores = Vec::new();
            for item in work.left.drain(..take) {
                match item {
                    ApplyItem::Place(pos, intent) => {
                        staged.insert(pos, intent);
                    }
                    ApplyItem::Restore(pos, state) => restores.push((pos, state)),
                }
            }
            if !staged.is_empty() {
                let (placements, undo, skipped, _) = self
                    .prepare_from_staged(staged, true, &BTreeMap::new())
                    .map_err(|e| e.to_string())?;
                work.skipped += skipped;
                let mut runs = Vec::new();
                for p in &placements {
                    work.grow(p.pos);
                    if work.dry {
                        continue;
                    }
                    if work.updates {
                        self.put_block(p.pos, p.target_state)
                            .map_err(|e| e.to_string())?;
                    } else {
                        runs.push(one_block_run(p.pos, p.target_state));
                    }
                }
                if !runs.is_empty() {
                    self.make_runs(&runs);
                }
                work.placed += placements.len();
                work.previous.extend(undo.previous);
            }
            let mut runs = Vec::new();
            for (pos, state) in restores {
                let parsed = parse_state(&state).map_err(|e| e.to_string())?;
                let sid = self
                    .pack
                    .assets
                    .registry
                    .resolve(&parsed)
                    .map_err(|e| e.to_string())?;
                if work.updates {
                    self.put_block(pos, sid).map_err(|e| e.to_string())?;
                } else {
                    runs.push(one_block_run(pos, sid));
                }
                work.placed += 1;
            }
            if !runs.is_empty() {
                self.make_runs(&runs);
            }
            if std::time::Instant::now() >= until {
                return Ok(work.left.is_empty());
            }
        }
    }

    /// The answer for finished `work`; a build's replaced blocks go on the undo stack.
    pub(in crate::game) fn finish_server_apply(&mut self, work: ServerApply) -> Value {
        let bounds = match (work.lo, work.hi) {
            (Some(lo), Some(hi)) => json!([lo, hi]),
            _ => Value::Null,
        };
        if let Some(steps) = work.undo_steps {
            return json!({
                "ok": true,
                "undone_steps": steps,
                "restored_blocks": work.placed,
                "undo_depth": self.builder.undo_stack.len(),
            });
        }
        if work.dry {
            return json!({
                "ok": true,
                "dry_run": true,
                "blocks": work.placed,
                "skipped_unloaded": work.skipped,
                "bounds": bounds,
            });
        }
        self.push_undo(UndoEntry {
            previous: work.previous,
            consumed: BTreeMap::new(),
        });
        json!({
            "ok": true,
            "placed": work.placed,
            "skipped_unloaded": work.skipped,
            "bounds": bounds,
            "undo_depth": self.builder.undo_stack.len(),
            "planned_by": work.planned_by,
            "plan_ms": work.plan_ms,
        })
    }

    fn execute_build_undo(&mut self, steps: usize, reply: &Sender<String>) -> Result<Handled> {
        if self.builder.undo_stack.is_empty() {
            return Err("nothing to undo".into());
        }
        if self.remote.is_some() && self.builder.remote_job.is_some() {
            return Err("another remote build is already running; wait or run stop".into());
        }
        let mut restore: BTreeMap<[i32; 3], String> = BTreeMap::new();
        let mut refund: BTreeMap<String, u32> = BTreeMap::new();
        let mut popped = 0usize;
        for _ in 0..steps {
            let Some(entry) = self.builder.undo_stack.pop() else {
                break;
            };
            popped += 1;
            for (pos, state_str) in entry.previous {
                restore.insert(pos, state_str);
            }
            for (item, count) in entry.consumed {
                *refund.entry(item).or_insert(0) += count;
            }
        }

        let restored_count = restore.len();
        let creative = self.creative;
        let undo_depth = self.builder.undo_stack.len();

        if let Some(server) = &self.integrated {
            let restore_vec: Vec<([i32; 3], String)> = restore.into_iter().collect();
            let refund_clone = refund.clone();
            server
                .call(move |g| {
                    g.in_owner_level(move |g| -> std::result::Result<(), String> {
                        for (pos, state_str) in restore_vec {
                            let parsed = parse_state(&state_str).map_err(|e| e.to_string())?;
                            let sid = g
                                .pack
                                .assets
                                .registry
                                .resolve(&parsed)
                                .map_err(|e| e.to_string())?;
                            g.put_block(pos, sid).map_err(|e| e.to_string())?;
                        }
                        if !creative {
                            for (item, count) in refund_clone {
                                if count > 0 {
                                    g.owner_console_command(&format!("give @s {item} {count}"));
                                }
                            }
                        }
                        Ok(())
                    })
                })
                .ok_or(super::integrated::NO_ANSWER)?
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            return Ok(Handled::Reply(json!({
                "ok": true,
                "undone_steps": popped,
                "restored_blocks": restored_count,
                "refunded": if creative { BTreeMap::new() } else { refund },
                "undo_depth": undo_depth,
            })));
        }

        if self.remote.is_some() {
            let mut commands: VecDeque<String> =
                compress_to_commands(&restore).into_iter().collect();
            if !creative {
                for (item, &count) in &refund {
                    if count > 0 {
                        commands.push_back(format!("/give @s {item} {count}"));
                    }
                }
            }
            let total = commands.len();
            let summary = json!({
                "ok": true,
                "remote": true,
                "undone_steps": popped,
                "restored_blocks": restored_count,
                "refunded": if creative { BTreeMap::new() } else { refund },
                "commands_sent": total,
                "undo_depth": undo_depth,
            });
            if total == 0 {
                return Ok(Handled::Reply(summary));
            }
            self.builder.remote_job = Some(RemoteBuildJob {
                commands,
                sent: 0,
                total,
                last_tick: self.ticks,
                baseline_chat: self.ui.chat.recent_lines(6),
                reply: reply.clone(),
                summary,
            });
            return Ok(Handled::Deferred);
        }

        for (pos, state_str) in restore {
            let parsed = parse_state(&state_str)?;
            let sid = self.pack.assets.registry.resolve(&parsed)?;
            self.put_block(pos, sid)?;
        }
        if !creative {
            self.refund_local_inventory(&refund);
        }
        Ok(Handled::Reply(json!({
            "ok": true,
            "undone_steps": popped,
            "restored_blocks": restored_count,
            "refunded": if creative { BTreeMap::new() } else { refund },
            "undo_depth": undo_depth,
        })))
    }

    fn push_undo(&mut self, entry: UndoEntry) {
        if entry.previous.is_empty() && entry.consumed.is_empty() {
            return;
        }
        if self.builder.undo_stack.len() >= MAX_UNDO_DEPTH {
            self.builder.undo_stack.remove(0);
        }
        self.builder.undo_stack.push(entry);
    }

    fn deduct_local_inventory(&mut self, needed: &BTreeMap<String, u32>) {
        for (item, &amount) in needed {
            let mut rem = amount;
            for slot in self
                .inventory
                .iter_mut()
                .chain(std::iter::once(&mut self.offhand))
            {
                if rem == 0 {
                    break;
                }
                let Some(stack) = slot.as_mut() else {
                    continue;
                };
                if &*stack.item == item.as_str() {
                    let take = rem.min(stack.count);
                    stack.count -= take;
                    rem -= take;
                    if stack.count == 0 {
                        *slot = None;
                    }
                }
            }
        }
    }

    fn refund_local_inventory(&mut self, refund: &BTreeMap<String, u32>) {
        let items = self.res.items().clone();
        for (item, &amount) in refund {
            let max_stack = items.items.get(item.as_str()).map_or(64, |i| i.max_stack);
            let mut left = amount;
            while left > 0 {
                let n = left.min(max_stack);
                left -= n;
                let _ = self.add_stack_to_inventory(ItemStack {
                    item: item.as_str().into(),
                    count: n,
                    damage: 0,
                    extra: None,
                });
            }
        }
    }
}

/// Items a dedicated server's build applies in one go before it looks at the clock.
const SLICE: usize = 256;
/// A slice without block updates: the sections are written at once, so more blocks fit a tick's budget.
const FAST_SLICE: usize = 8192;

/// One block as a bulk edit's run (`World::edit_runs`).
fn one_block_run(pos: [i32; 3], state: BlockStateId) -> horizon_client::block_edit::Run {
    horizon_client::block_edit::Run {
        x: pos[0],
        z: pos[2],
        y0: pos[1],
        y1: pos[1],
        state: state.0,
        only: None,
    }
}

/// One block of a dedicated server's build or undo.
pub(in crate::game) enum ApplyItem {
    Place([i32; 3], StagedIntent),
    Restore([i32; 3], String),
}

/// A dedicated server's build or undo applied over ticks (`apply_server_slice`).
#[derive(Default)]
pub(in crate::game) struct ServerApply {
    left: VecDeque<ApplyItem>,
    dry: bool,
    /// An undo of this many builds.
    undo_steps: Option<usize>,
    placed: usize,
    skipped: usize,
    previous: Vec<([i32; 3], String)>,
    lo: Option<[i32; 3]>,
    hi: Option<[i32; 3]>,
    /// Who worked the plan out (gpu, cpu, rasterize) and how long it took.
    planned_by: &'static str,
    plan_ms: f64,
    /// Block by block as a player's (`Level.setBlock` with every update: sand falls, water flows, redstone
    /// reacts), when true; else whole sections at once with nothing round them told, as `fill ... strict` and
    /// WorldEdit's fast mode do, the light worked out again per chunk and the chunks sent whole.
    pub(in crate::game) updates: bool,
}

impl ServerApply {
    /// Takes in a region's finished work (a build done region by region): its counts, what it replaced
    /// (one undo for the whole build) and its bounds.
    pub(in crate::game) fn absorb(&mut self, done: ServerApply) {
        self.placed += done.placed;
        self.skipped += done.skipped;
        self.previous.extend(done.previous);
        for p in [done.lo, done.hi].into_iter().flatten() {
            self.grow(p);
        }
    }

    /// An empty total for a build done region by region, planned by `by` in `ms`.
    pub(in crate::game) fn total(by: &'static str, ms: f64, dry: bool) -> Self {
        ServerApply {
            planned_by: by,
            plan_ms: ms,
            dry,
            ..ServerApply::default()
        }
    }

    fn grow(&mut self, p: [i32; 3]) {
        self.lo = Some(
            self.lo
                .map_or(p, |l| [l[0].min(p[0]), l[1].min(p[1]), l[2].min(p[2])]),
        );
        self.hi = Some(
            self.hi
                .map_or(p, |h| [h[0].max(p[0]), h[1].max(p[1]), h[2].max(p[2])]),
        );
    }

    /// The blocks left to apply and what goes there, in order: what a comparison of plans compares.
    pub(in crate::game) fn outline(&self) -> Vec<([i32; 3], String)> {
        self.left
            .iter()
            .map(|item| match item {
                ApplyItem::Place(pos, staged) => (*pos, format!("{:?}", staged.intent)),
                ApplyItem::Restore(pos, state) => (*pos, state.clone()),
            })
            .collect()
    }
}

/// A dedicated server's build planned off the game thread: `ground` answers the surface height a road or
/// terraforming follows (snapshotted in the ticks before). Pure: the same request and ground give the same
/// plan on any thread.
/// One region's share of a grid plan (`cells`, the GPU's or the CPU's threads'): the blocks of the grid
/// cells `indices`, as `plan_server_build` would place them.
pub(in crate::game) fn grid_region_apply(
    request: &BuildRequest,
    grid: &horizon_client::builder::grid::GridPlan,
    cells: &[u16],
    indices: &[u32],
) -> std::result::Result<ServerApply, String> {
    let rotation = normalize_rotation(request.rotation).map_err(|e| e.to_string())?;
    let transforms = vec![(request.mirror, rotation)];
    let left = indices
        .iter()
        .map(|&i| {
            let i = i as usize;
            let intent = horizon_client::builder::VoxelIntent {
                block: grid.palette[usize::from(cells[i]) - 1].clone(),
                filter: horizon_client::builder::FilterMode::All,
                replace: None,
            };
            ApplyItem::Place(
                grid.world_pos(request, rotation, i),
                StagedIntent {
                    intent,
                    transforms: transforms.clone(),
                },
            )
        })
        .collect();
    Ok(ServerApply {
        left,
        dry: request.dry_run,
        ..ServerApply::default()
    })
}

pub(in crate::game) fn plan_server_build(
    request: &BuildRequest,
    ground: &dyn Fn(i32, i32) -> Option<i32>,
    max_blocks: usize,
) -> std::result::Result<ServerApply, String> {
    let rotation = normalize_rotation(request.rotation).map_err(|e| e.to_string())?;
    let transforms = vec![(request.mirror, rotation)];
    let started = std::time::Instant::now();
    // A plan of boxes, shapes and flattening is a grid the GPU (or the CPU's threads) fills at once.
    if let Some(grid) = horizon_client::builder::grid::grid_plan(request, ground) {
        let (cells, by) = horizon_client::builder::grid::cells(&grid.plan);
        let blocks = grid.blocks(request, &cells)?;
        if blocks.len() > max_blocks {
            return Err(format!(
                "build exceeds limit of {max_blocks} blocks per request"
            ));
        }
        let left = blocks
            .into_iter()
            .map(|(pos, block)| {
                let intent = horizon_client::builder::VoxelIntent {
                    block: block.to_owned(),
                    filter: horizon_client::builder::FilterMode::All,
                    replace: None,
                };
                ApplyItem::Place(
                    pos,
                    StagedIntent {
                        intent,
                        transforms: transforms.clone(),
                    },
                )
            })
            .collect();
        return Ok(ServerApply {
            left,
            dry: request.dry_run,
            planned_by: by,
            plan_ms: started.elapsed().as_secs_f64() * 1000.0,
            ..ServerApply::default()
        });
    }
    let intents = horizon_client::builder::rasterize(request, ground, max_blocks)?;
    Ok(ServerApply {
        planned_by: "rasterize",
        plan_ms: started.elapsed().as_secs_f64() * 1000.0,
        left: intents
            .into_iter()
            .map(|(pos, intent)| {
                ApplyItem::Place(
                    pos,
                    StagedIntent {
                        intent,
                        transforms: transforms.clone(),
                    },
                )
            })
            .collect(),
        dry: request.dry_run,
        ..ServerApply::default()
    })
}

impl Game<'_> {
    /// Sets one block by its state's text, as a script does (an AI player's last resort for a block its
    /// hands can't reach at all).
    pub(in crate::game) fn set_block_by_script(
        &mut self,
        pos: [i32; 3],
        state: &str,
    ) -> std::result::Result<(), String> {
        let parsed = parse_state(state).map_err(|e| e.to_string())?;
        let sid = self
            .pack
            .assets
            .registry
            .resolve(&parsed)
            .map_err(|e| e.to_string())?;
        self.put_block(pos, sid).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// The undo of builds popped newest first: each block back as the oldest of them found it (it is what was
/// there before all of them). Millions of blocks for a big build: run it off the tick.
pub(in crate::game) fn merge_undo(popped: Vec<Vec<([i32; 3], String)>>) -> ServerApply {
    let steps = popped.len();
    let left: VecDeque<ApplyItem> = if steps == 1 {
        // One build: its blocks are already each once.
        popped
            .into_iter()
            .flatten()
            .map(|(pos, state)| ApplyItem::Restore(pos, state))
            .collect()
    } else {
        let mut restore: BTreeMap<[i32; 3], String> = BTreeMap::new();
        for previous in popped {
            restore.extend(previous);
        }
        restore
            .into_iter()
            .map(|(pos, state)| ApplyItem::Restore(pos, state))
            .collect()
    };
    ServerApply {
        left,
        dry: false,
        undo_steps: Some(steps),
        ..ServerApply::default()
    }
}

impl ServerApply {
    /// The blocks an undo puts back, in order.
    #[cfg(test)]
    pub(in crate::game) fn restores(&self) -> Vec<([i32; 3], String)> {
        self.left
            .iter()
            .filter_map(|item| match item {
                ApplyItem::Restore(pos, state) => Some((*pos, state.clone())),
                ApplyItem::Place(..) => None,
            })
            .collect()
    }

    /// The plan's blocks and what goes there, as planned (an AI player's hands place them itself).
    pub(in crate::game) fn planned_blocks(&self) -> Vec<([i32; 3], String)> {
        self.left
            .iter()
            .filter_map(|item| match item {
                ApplyItem::Place(pos, staged) => Some((*pos, staged.intent.block.clone())),
                ApplyItem::Restore(..) => None,
            })
            .collect()
    }
}

fn compute_bounds(positions: impl Iterator<Item = [i32; 3]>) -> Value {
    let mut lo: Option<[i32; 3]> = None;
    let mut hi: Option<[i32; 3]> = None;
    for p in positions {
        lo = Some(match lo {
            Some(l) => [l[0].min(p[0]), l[1].min(p[1]), l[2].min(p[2])],
            None => p,
        });
        hi = Some(match hi {
            Some(h) => [h[0].max(p[0]), h[1].max(p[1]), h[2].max(p[2])],
            None => p,
        });
    }
    match (lo, hi) {
        (Some(l), Some(h)) => json!([l, h]),
        _ => Value::Null,
    }
}
