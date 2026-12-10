//! The launcher's Servers page (docs/design/server-content-delivery.md, section 9): the servers of this
//! computer, kept in `<game dir>/servers/<name>/`, each run by `horizon-server` beside the game. The
//! page lists them, creates one, starts and stops them, and acts on their players and world through
//! each server's control API (`.horizon/api.json`: its address and token, loopback only). The same
//! API serves the server's web panel, so both show the same thing.
//!
//! The work runs on one thread ([`Servers`]): the page sends it [`Job`]s and reads its [`Snapshot`],
//! which it refreshes every two seconds while the launcher keeps it.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The folder under the game folder that holds the servers.
pub const FOLDER: &str = "servers";
/// The first port a new server takes, then the next free one.
pub const FIRST_PORT: u16 = 25565;
/// How long a call to a server's API may take.
const TIMEOUT: Duration = Duration::from_secs(3);
/// How often the snapshot is refreshed.
const EVERY: Duration = Duration::from_secs(2);

/// Where a server is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No supervisor answers: the server is off.
    Off,
    /// The supervisor runs; the game is starting or stopping.
    Starting,
    /// The game runs.
    Running,
    /// The supervisor runs but the game is stopped (crashed, or stopped from the panel).
    Stopped,
}

/// The experiments the Server page switches in `server.toml`: section, key and the label's string. They
/// change how the game behaves, so they are off by default and apply at the next start.
pub const EXPERIMENTS: [(&str, &str, &str); 3] = [
    ("gpu", "enabled", "horizon.launcher.server.exp.gpu"),
    (
        "engine",
        "parallel_tick",
        "horizon.launcher.server.exp.parallel_tick",
    ),
    ("entities", "dab", "horizon.launcher.server.exp.dab"),
];

/// What the running game reports, for the Server page's load lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    pub tps: Option<f64>,
    pub mspt_p95: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub cpu_percent: Option<f64>,
    pub chunks: Option<u64>,
    /// The terrain on the GPU, when it runs: the share of chunks it gave (%), its answers waiting in RAM
    /// and their cap (MB, 0 when unknown).
    pub gpu: Option<(u64, u64, u64)>,
}

impl Load {
    fn of(status: &Value) -> Self {
        let sample = &status["sample"];
        let game = &sample["game"];
        let gpu = &game["gpu"];
        Load {
            tps: game["tps"].as_f64(),
            mspt_p95: game["mspt"]["p95"].as_f64(),
            rss_bytes: sample["rss_bytes"].as_u64(),
            cpu_percent: sample["cpu_percent"].as_f64(),
            chunks: game["chunks"].as_u64(),
            gpu: gpu.is_object().then(|| {
                let taken = gpu["taken"].as_u64().unwrap_or(0);
                let all = taken + gpu["generated_without"].as_u64().unwrap_or(0);
                (
                    (taken * 100).checked_div(all).unwrap_or(0),
                    gpu["ready_mb"].as_u64().unwrap_or(0),
                    gpu["budget_mb"].as_u64().unwrap_or(0),
                )
            }),
        }
    }
}

/// One server of this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub dir: PathBuf,
    /// Its folder's name.
    pub id: String,
    /// `server.motd`, or the folder's name.
    pub name: String,
    pub port: u16,
    pub state: State,
    /// Who is online (the running game's names).
    pub players: Vec<String>,
    pub max_players: Option<u64>,
    /// What the running game reports.
    pub load: Option<Load>,
    /// [`EXPERIMENTS`] as `server.toml` has them.
    pub experiments: [bool; EXPERIMENTS.len()],
}

/// What the page last heard from the thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// `horizon-server` isn't beside the game.
    NoProgram,
    Created(String),
    Starting(String),
    Stopping(String),
    /// What the server answered (its console lines).
    Done(String),
    /// An experiment switched in `server.toml`: it applies at the next start.
    Saved,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub servers: Vec<Server>,
    /// Whether `horizon-server` was found beside the game.
    pub program: bool,
    /// A job is running (creating a server).
    pub busy: bool,
    /// The latest note, taken by the page once.
    pub note: Option<Note>,
    /// A web panel login link to open, taken by the page once.
    pub link: Option<String>,
}

/// What the page asks the thread to do.
#[derive(Clone, Debug)]
pub enum Job {
    Refresh,
    /// A new server with the game files at `resources`; `player` is made an operator. `online`: check
    /// accounts with Minecraft (a Microsoft account plays); off for other accounts.
    Create {
        resources: PathBuf,
        player: Option<String>,
        online: bool,
    },
    Start(PathBuf),
    Stop(PathBuf),
    /// `POST path` with `body` on the server in the folder.
    Act {
        dir: PathBuf,
        path: String,
        body: Value,
    },
    /// A login link for the server's web panel.
    PanelLink(PathBuf),
    /// Switches [`EXPERIMENTS`]`[index]` in the server's `server.toml` (this computer's owner may: the
    /// launcher writes the file as `horizon-server config set` does, comments kept).
    SetExperiment {
        dir: PathBuf,
        index: usize,
        on: bool,
    },
}

/// The thread and what it found.
pub struct Servers {
    jobs: Sender<Job>,
    snapshot: Arc<Mutex<Snapshot>>,
}

impl Servers {
    /// Starts the thread for the servers under `game_dir`.
    pub fn start(game_dir: PathBuf) -> std::io::Result<Self> {
        let (jobs, inbox) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Snapshot {
            program: program().is_some(),
            ..Snapshot::default()
        }));
        let shared = snapshot.clone();
        std::thread::Builder::new()
            .name("launcher servers".into())
            .spawn(move || work(&game_dir, &inbox, &shared))?;
        let servers = Servers { jobs, snapshot };
        servers.send(Job::Refresh);
        Ok(servers)
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// What the thread found last.
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The note and the link, once: the page shows the one and opens the other.
    pub fn take(&self) -> (Option<Note>, Option<String>) {
        let mut s = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        (s.note.take(), s.link.take())
    }
}

fn work(game_dir: &Path, inbox: &Receiver<Job>, shared: &Mutex<Snapshot>) {
    let set =
        |f: &mut dyn FnMut(&mut Snapshot)| f(&mut shared.lock().unwrap_or_else(|e| e.into_inner()));
    loop {
        let job = match inbox.recv_timeout(EVERY) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => Job::Refresh,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let note = match job {
            Job::Refresh => None,
            Job::Create {
                resources,
                player,
                online,
            } => {
                set(&mut |s| s.busy = true);
                let made = create(game_dir, &resources, player.as_deref(), online);
                set(&mut |s| s.busy = false);
                Some(match made {
                    Ok(id) => Note::Created(id),
                    Err(e) => Note::Failed(e),
                })
            }
            Job::Start(dir) => Some(match start(&dir) {
                Ok(()) => Note::Starting(id_of(&dir)),
                Err(e) => Note::Failed(e),
            }),
            Job::Stop(dir) => Some(match call(&dir, "POST", "/api/v1/stop", None) {
                Ok(_) => Note::Stopping(id_of(&dir)),
                Err(e) => Note::Failed(e),
            }),
            Job::Act { dir, path, body } => Some(match call(&dir, "POST", &path, Some(&body)) {
                Ok(reply) => Note::Done(output(&reply)),
                Err(e) => Note::Failed(e),
            }),
            Job::SetExperiment { dir, index, on } => Some(match EXPERIMENTS.get(index) {
                Some((section, key, _)) => match horizon_server_launch::config::update(
                    &dir,
                    section,
                    key,
                    toml::Value::Boolean(on),
                ) {
                    Ok(()) => Note::Saved,
                    Err(e) => Note::Failed(e),
                },
                None => Note::Failed("no such experiment".into()),
            }),
            Job::PanelLink(dir) => match panel_login(&dir, &mut |note| {
                set(&mut |s| s.note = Some(note.clone()));
            }) {
                Ok(reply) => {
                    if let Some(url) = reply["url"].as_str() {
                        let url = url.to_owned();
                        set(&mut |s| s.link = Some(url.clone()));
                    }
                    None
                }
                Err(e) => Some(Note::Failed(e)),
            },
        };
        let servers = list(game_dir);
        set(&mut |s| {
            s.servers = servers.clone();
            if note.is_some() {
                s.note = note.clone();
            }
        });
    }
}

/// How long the panel button waits for a server it started to answer.
const PANEL_WAIT: Duration = Duration::from_secs(90);

/// A login link for the server's web panel. A server that is off is started first (the panel lives in its
/// supervisor), told with `tell`, and waited for.
fn panel_login(dir: &Path, tell: &mut dyn FnMut(Note)) -> Result<Value, String> {
    if endpoint(dir).is_none() {
        start(dir)?;
        tell(Note::Starting(id_of(dir)));
        let until = std::time::Instant::now() + PANEL_WAIT;
        let mut last = "the server didn't start in time".to_owned();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if endpoint(dir).is_some() {
                match call(dir, "POST", "/api/v1/panel/login", None) {
                    Ok(reply) => return Ok(reply),
                    Err(e) => last = e,
                }
            }
            if std::time::Instant::now() > until {
                return Err(last);
            }
        }
    }
    call(dir, "POST", "/api/v1/panel/login", None)
}

/// The panel window's program, beside the launcher's own.
pub const PANEL_PROGRAM: &str = if cfg!(windows) {
    "magnetite-panel.exe"
} else {
    "magnetite-panel"
};

/// Opens a server's web panel at `url` (a login link) in a window of its own (`magnetite-panel`, beside the
/// launcher), titled with the server's `name`; without that program, with `fallback` (the browser).
pub fn open_panel(url: &str, name: &str, fallback: &dyn Fn(&str)) {
    let program = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(PANEL_PROGRAM)))
        .filter(|p| p.is_file());
    let opened = program.is_some_and(|p| {
        Command::new(p)
            .arg(url)
            .arg(format!("{name} · Magnetite"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| log::warn!("Horizon: the panel window: {e}"))
            .is_ok()
    });
    if !opened {
        fallback(url);
    }
}

fn id_of(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The console lines of an action's reply, one per line.
fn output(reply: &Value) -> String {
    reply["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `horizon-server` beside the game's executable.
pub fn program() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "horizon-server.exe"
    } else {
        "horizon-server"
    };
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

/// The servers under `game_dir`, by folder name, each with what its API says.
pub fn list(game_dir: &Path) -> Vec<Server> {
    let mut out: Vec<Server> = std::fs::read_dir(game_dir.join(FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|d| d.join("server.toml").is_file())
        .map(|dir| read(&dir))
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// A server's settings, and its state from its API.
fn read(dir: &Path) -> Server {
    let config: toml::Table = std::fs::read_to_string(dir.join("server.toml"))
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or_default();
    let server = config.get("server");
    let id = id_of(dir);
    let name = server
        .and_then(|s| s.get("motd"))
        .and_then(|m| m.as_str())
        .filter(|m| !m.trim().is_empty())
        .map_or_else(|| id.clone(), str::to_owned);
    let port = server
        .and_then(|s| s.get("port"))
        .and_then(|p| p.as_integer())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(FIRST_PORT);
    let mut found = Server {
        dir: dir.to_owned(),
        id,
        name,
        port,
        state: State::Off,
        players: Vec::new(),
        max_players: None,
        load: None,
        experiments: EXPERIMENTS.map(|(section, key, _)| {
            config
                .get(section)
                .and_then(|s| s.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        }),
    };
    if let Ok(status) = call(dir, "GET", "/api/v1/status", None) {
        found.state = match status["phase"].as_str() {
            Some("running") => State::Running,
            Some("stopped") => State::Stopped,
            _ => State::Starting,
        };
        let game = &status["sample"]["game"];
        found.players = game["players"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["name"].as_str().map(str::to_owned))
            .collect();
        found.max_players = game["max_players"].as_u64();
        if found.state == State::Running {
            found.load = Some(Load::of(&status));
        }
    }
    found
}

/// The address and token of a server's API, while its supervisor runs.
fn endpoint(dir: &Path) -> Option<(String, String)> {
    let file: Value =
        serde_json::from_slice(&std::fs::read(dir.join(".horizon/api.json")).ok()?).ok()?;
    let address = file["address"].as_str()?;
    // Only this computer: the launcher never reaches for a server elsewhere.
    let ip: std::net::SocketAddr = address.parse().ok()?;
    ip.ip().is_loopback().then(|| {
        (
            address.to_owned(),
            file["token"].as_str().unwrap_or_default().to_owned(),
        )
    })
}

/// Calls a server's API; the error is its `error`, or why it didn't answer.
pub fn call(dir: &Path, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let (address, token) = endpoint(dir).ok_or("the server isn't running")?;
    let agent = ureq::AgentBuilder::new().timeout(TIMEOUT).build();
    let request = agent
        .request(method, &format!("http://{address}{path}"))
        .set("Authorization", &format!("Bearer {token}"));
    let parse = |text: String| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string());
    let answer = match (body, method) {
        (None, "GET") => request.call(),
        (body, _) => request
            .set("Content-Type", "application/json")
            .send_string(&body.cloned().unwrap_or_else(|| json!({})).to_string()),
    };
    match answer {
        Ok(response) => parse(response.into_string().map_err(|e| e.to_string())?),
        Err(ureq::Error::Status(_, response)) => {
            let value = response
                .into_string()
                .ok()
                .and_then(|t| parse(t).ok())
                .unwrap_or(Value::Null);
            Err(value["error"].as_str().unwrap_or("error").to_owned())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// A command of `horizon-server` on `dir`, with no window of its own.
fn supervisor(dir: &Path) -> Result<Command, String> {
    let program = program().ok_or("horizon-server isn't beside the game")?;
    let mut command = Command::new(program);
    command.arg("--dir").arg(dir).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up.
        command.creation_flags(0x0800_0000);
    }
    Ok(command)
}

/// Runs `horizon-server` to its end; the error is the last line it wrote.
fn run(dir: &Path, args: &[&str]) -> Result<(), String> {
    let out = supervisor(dir)?
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    Err(text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("horizon-server failed")
        .trim_start_matches("horizon-server: ")
        .to_owned())
}

/// `horizon-server start`, not waited for: it returns once the game is up, and the snapshot shows it.
fn start(dir: &Path) -> Result<(), String> {
    let mut child = supervisor(dir)?
        .arg("start")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The next free folder and port: `server-1`, `server-2`... and 25565, 25566... no other server takes.
pub fn next_free(game_dir: &Path) -> (String, u16) {
    let taken = list(game_dir);
    let id = (1..)
        .map(|n| format!("server-{n}"))
        .find(|id| !game_dir.join(FOLDER).join(id).exists())
        .expect("a free name");
    let port = (FIRST_PORT..=u16::MAX)
        .find(|p| taken.iter().all(|s| s.port != *p))
        .unwrap_or(FIRST_PORT);
    (id, port)
}

/// A new server: `horizon-server init` in the next free folder (the EULA agreed to on the page),
/// pointed at the launcher's game files.
fn create(
    game_dir: &Path,
    resources: &Path,
    player: Option<&str>,
    online: bool,
) -> Result<String, String> {
    if program().is_none() {
        return Err("horizon-server isn't beside the game".into());
    }
    let (id, port) = next_free(game_dir);
    let dir = game_dir.join(FOLDER).join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let port = port.to_string();
    let mut args = vec![
        "init", "--eula", "--yes", "--world", "world", "--port", &port,
    ];
    if let Some(player) = player {
        args.extend(["--whitelist", "--player", player, "--op", player]);
    } else {
        args.push("--no-whitelist");
    }
    if !online {
        args.push("--offline");
    }
    let made = run(&dir, &args).and_then(|()| {
        let resources = format!("engine.resources={}", resources.display());
        run(&dir, &["config", "set", &resources])
    });
    if let Err(e) = made {
        // Nothing half made is left: a folder without server.toml isn't listed, but it holds the name.
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("launcher-servers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        dir
    }

    fn server(game_dir: &Path, id: &str, port: u16) -> PathBuf {
        let dir = game_dir.join(FOLDER).join(id);
        std::fs::create_dir_all(dir.join(".horizon")).unwrap();
        std::fs::write(
            dir.join("server.toml"),
            format!("[server]\nmotd = \"Home {id}\"\nport = {port}\n"),
        )
        .unwrap();
        dir
    }

    #[test]
    fn servers_are_listed_with_their_names_and_ports_and_new_ones_take_free_ones() {
        let game = scratch("list");
        server(&game, "server-1", 25565);
        server(&game, "server-2", 25566);
        std::fs::create_dir_all(game.join(FOLDER).join("not-a-server")).unwrap();
        let found = list(&game);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "Home server-1");
        assert_eq!(found[1].port, 25566);
        assert!(found.iter().all(|s| s.state == State::Off));
        // `not-a-server` holds its name even without server.toml.
        assert_eq!(next_free(&game), ("server-3".into(), 25567));
        let _ = std::fs::remove_dir_all(&game);
    }

    /// One HTTP answer from a socket on this computer, and the request it got.
    fn answer_once(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = vec![0; 4096];
            let n = stream.read(&mut request).unwrap();
            let body = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(body.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..n]).into_owned()
        });
        (address, handle)
    }

    #[test]
    fn a_running_server_reports_its_players_through_its_api_with_the_token() {
        let game = scratch("status");
        let dir = server(&game, "server-1", 25565);
        let (address, request) = answer_once(
            r#"{"phase":"running","sample":{"game":{"players":[{"name":"Lou"},{"name":"Kim"}],"max_players":20}}}"#,
        );
        std::fs::write(
            dir.join(".horizon/api.json"),
            json!({"address": address, "token": "secret-token-123"}).to_string(),
        )
        .unwrap();
        let found = read(&dir);
        assert_eq!(found.state, State::Running);
        assert_eq!(found.players, ["Lou", "Kim"]);
        assert_eq!(found.max_players, Some(20));
        let request = request.join().unwrap();
        assert!(request.starts_with("GET /api/v1/status"));
        assert!(request.contains("Bearer secret-token-123"), "{request}");
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn an_api_beyond_this_computer_is_never_called() {
        let game = scratch("remote");
        let dir = server(&game, "server-1", 25565);
        std::fs::write(
            dir.join(".horizon/api.json"),
            json!({"address": "203.0.113.7:8131", "token": "t"}).to_string(),
        )
        .unwrap();
        assert!(endpoint(&dir).is_none());
        assert_eq!(read(&dir).state, State::Off);
        let _ = std::fs::remove_dir_all(&game);
    }
}
