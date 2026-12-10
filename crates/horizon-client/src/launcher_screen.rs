//! The launcher (`docs/unification/launcher.md`): the screen between signing in and the game on
//! Android, iOS and PC, in the Magnetic Field look (deep obsidian surfaces, cool indigo accent,
//! geometric Magnetite brand mark). Drawn on the boot screen's window and atlas
//! (`game/runtime/boot.rs`): one layout for drawing and for taps, kept from the last draw, and
//! plain actions out that the boot loop acts on.
//!
//! What it shows comes in as a [`View`]; what a tap asks for goes out as an [`Action`]. It holds no
//! settings of its own: their values are the game's files', read and written by the boot loop.
use crate::boot_screen::{BootAction, Content, ElyField, Rect, wrap};
use crate::lang;
use crate::ui_theme::{Face, Ui};
use std::cell::{Cell, RefCell};

/// The column the launcher lays out for on a portrait phone, in dp.
const COLUMN_DP: f32 = 420.0;
/// The side margin and the gap between plates.
const MARGIN: f32 = 16.0;
const GAP: f32 = 10.0;
/// A standard row's and button's height.
const ROW: f32 = 54.0;
/// The status bar and notch at the top on a phone without explicit insets.
const TOP: f32 = 36.0;
/// A wide window: the sidebar's width, the widest the centred content grows, and thresholds.
const SIDEBAR: f32 = 248.0;
const CONTENT_MAX: f32 = 1120.0;
const WIDE_MIN: f32 = 640.0;
const TWO_COL_MIN: f32 = 700.0;

/// Magnetic Field palette (obsidian surfaces + cool magnetic indigo accent `#9a86ff`).
mod palette {
    use crate::ui_theme::color::hex;

    pub const BG: u32 = hex(0x0b0c12, 255);
    pub const SIDEBAR: u32 = hex(0x10111a, 255);
    pub const SURFACE: u32 = hex(0x151724, 255);
    pub const SURFACE_2: u32 = hex(0x1d2033, 255);
    pub const INSET: u32 = hex(0x0b0c12, 165);
    pub const HOVER: u32 = hex(0x9a86ff, 22);
    pub const ACTIVE: u32 = hex(0x9a86ff, 40);
    pub const BORDER: u32 = hex(0xa79bff, 28);
    pub const BORDER_STRONG: u32 = hex(0x9a86ff, 92);
    pub const TEXT: u32 = hex(0xf1f2f9, 255);
    pub const MUTED: u32 = hex(0x9296ae, 255);
    pub const DIM: u32 = hex(0x626680, 255);
    pub const ACCENT: u32 = hex(0x9a86ff, 255);
    pub const ACCENT_HOVER: u32 = hex(0xaba0ff, 255);
    pub const ON_ACCENT: u32 = hex(0x0b0c12, 255);
    pub const STATUS_OK: u32 = hex(0x45c27a, 255);
    pub const STATUS_WARN: u32 = hex(0xf2c46b, 255);
    pub const DANGER: u32 = hex(0xf07a68, 255);
    pub const HERO_GLOW: u32 = hex(0x7c62ff, 34);
    pub const HERO_GLOW_END: u32 = hex(0x7c62ff, 0);
    pub const WATERMARK: u32 = hex(0x9a86ff, 26);
}

/// Whether `ui` lays out wide: a window wider than tall and wide enough for the sidebar.
fn wide(ui: &Ui) -> bool {
    ui.w > ui.h && ui.w >= WIDE_MIN
}

/// The full content pane beside the sidebar on a wide window, or the full window on a phone.
fn pane_for(ui: &Ui, insets: [f32; 4]) -> Rect {
    let [left, top, right, bottom] = insets;
    if wide(ui) {
        let x = left + SIDEBAR;
        Rect::new(
            x,
            top,
            (ui.w - x - right).max(200.0),
            (ui.h - top - bottom).max(200.0),
        )
    } else {
        Rect::new(0.0, 0.0, ui.w, ui.h)
    }
}

/// The page column: centred inside the content pane up to `CONTENT_MAX` on wide windows, or
/// screen less safe margins on a phone.
fn area_for(ui: &Ui, insets: [f32; 4]) -> Rect {
    let [left, top, right, bottom] = insets;
    if wide(ui) {
        let pane = pane_for(ui, insets);
        let pad = if pane.w > 960.0 { 36.0 } else { 24.0 };
        let w = (pane.w - 2.0 * pad).clamp(200.0, CONTENT_MAX);
        let x = pane.x + ((pane.w - w) / 2.0).max(pad);
        let y = pane.y + 20.0;
        Rect::new(x, y, w, (ui.h - y - 20.0 - bottom).max(160.0))
    } else {
        let x = MARGIN.max(left);
        let y = TOP.max(top + 8.0);
        Rect::new(
            x,
            y,
            ui.w - x - MARGIN.max(right),
            ui.h - y - MARGIN.max(bottom),
        )
    }
}

fn hovered(ui: &Ui, rect: Rect) -> bool {
    wide(ui) && ui.cursor.0 > 0.0 && ui.cursor.1 > 0.0 && rect.contains(ui.cursor)
}

fn hovered_below(ui: &Ui, rect: Rect, min_y: f32) -> bool {
    hovered(ui, rect) && ui.cursor.1 > min_y
}

fn fill_gradient(ui: &mut Ui, rect: Rect, top: u32, bottom: u32) {
    let k = ui.density / ui.batch.scale;
    ui.batch.fill_gradient(
        ui.atlas,
        (rect.x * k, rect.y * k, rect.w * k, rect.h * k),
        top,
        bottom,
    );
}

/// The launcher's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Settings,
    /// The kept accounts: pick the one that plays, remove one, add one.
    Accounts,
    /// The profiles: pick the one that plays, make a new one.
    Profiles,
    /// The current profile: its name, removing it.
    EditProfile,
    /// The profiles' Servers tab: a profile for each server whose mods the player took, which
    /// joins that server at once.
    ServerProfiles,
    /// A setting's values, the chosen one checked.
    Pick(Setting),
    /// The installed mods, each turned on or off.
    Mods,
    /// Magnetite's mod platform: what it offers, installing one.
    BrowseMods,
    /// One installed mod: what it is, on or off, its settings, removing it.
    Mod,
    /// The app's version and the newest one released.
    Updates,
    /// What the game keeps on the disk, and clearing what it can make again.
    Data,
    /// The version, the licences and the project's pages.
    About,
    /// The servers of this computer (a PC): each one, starting and stopping it, making a new one.
    Servers,
    /// One server of this computer: its players and its world.
    Server,
    /// The open server's folder: its files, a folder at a time.
    ServerFiles,
    /// One of its text files, in the editor.
    ServerFile,
}

/// A setting the settings page lists, by what it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Accounts,
    GraphicsApi,
    Resolution,
    FpsLimit,
    Memory,
    Sensitivity,
    Gyro,
    GyroSensitivity,
    Vibration,
    Cutout,
    Language,
    Updates,
    Data,
    About,
    Jit,
    /// Which mods servers may send (`content_client::ServerMods`).
    ServerMods,
}

impl Setting {
    fn label_key(self) -> &'static str {
        match self {
            Self::Accounts => "horizon.launcher.settings.accounts",
            Self::GraphicsApi => "horizon.launcher.settings.graphics_api",
            Self::Resolution => "horizon.launcher.settings.resolution",
            Self::FpsLimit => "horizon.launcher.settings.fps",
            Self::Memory => "horizon.launcher.settings.memory",
            Self::Sensitivity => "horizon.launcher.settings.sensitivity",
            Self::Gyro => "horizon.launcher.settings.gyro",
            Self::GyroSensitivity => "horizon.launcher.settings.gyro_sensitivity",
            Self::Vibration => "horizon.launcher.settings.vibration",
            Self::Cutout => "horizon.launcher.settings.cutout",
            Self::Language => "horizon.launcher.settings.language",
            Self::Updates => "horizon.launcher.settings.updates",
            Self::Data => "horizon.launcher.settings.data",
            Self::About => "horizon.launcher.settings.about",
            Self::Jit => "horizon.launcher.settings.jit",
            Self::ServerMods => "horizon.launcher.settings.server_mods",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Accounts => "launcher/accounts",
            Self::GraphicsApi => "launcher/graphics",
            Self::Resolution => "launcher/resolution",
            Self::FpsLimit => "launcher/fps",
            Self::Memory => "launcher/profile",
            Self::Sensitivity | Self::Gyro | Self::GyroSensitivity | Self::Vibration => {
                "launcher/controls"
            }
            Self::Cutout => "launcher/resolution",
            Self::Language => "launcher/language",
            Self::Updates => "launcher/refresh",
            Self::Data => "launcher/delete",
            Self::About => "launcher/info",
            Self::Jit => "launcher/fps",
            Self::ServerMods => "launcher/mods",
        }
    }
}

/// The settings page's sections, in order, with the settings each lists.
const SECTIONS: &[(&str, &[Setting])] = &[
    (
        "horizon.launcher.settings.section.accounts",
        &[Setting::Accounts],
    ),
    (
        "horizon.launcher.settings.section.graphics",
        &[
            Setting::GraphicsApi,
            Setting::Resolution,
            Setting::FpsLimit,
            Setting::Memory,
            Setting::Jit,
        ],
    ),
    (
        "horizon.launcher.settings.section.controls",
        &[
            Setting::Sensitivity,
            Setting::Gyro,
            Setting::GyroSensitivity,
            Setting::Vibration,
            Setting::Cutout,
        ],
    ),
    (
        "horizon.launcher.settings.section.app",
        &[
            Setting::Language,
            Setting::ServerMods,
            Setting::Updates,
            Setting::Data,
            Setting::About,
        ],
    ),
];

/// What a tap asks the boot loop for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A place that does nothing.
    None,
    Play,
    Open(Page),
    Back,
    /// Sign another account in (the header's people button).
    AddAccount,
    /// Make the kept account at this index the one that plays.
    PickAccount(usize),
    /// Remove the kept account at this index (asked twice: the first tap asks to confirm).
    RemoveAccount(usize),
    /// A sign-in page's own control, for the boot loop's controller.
    Boot(BootAction),
    /// Leave the sign-in pages without signing in.
    FlowBack,
    Mods,
    Controls,
    ShareLog,
    OpenFolder,
    /// Make the profile at this index the one that plays.
    PickProfile(usize),
    /// Select the profile at this index and open its edit page.
    EditProfile(usize),
    /// A new profile, from the current one's settings.
    NewProfile,
    /// Play the server's profile at this index: the game joins the server at once.
    PlayServer(usize),
    /// Forget the server's profile at this index (asked twice).
    ForgetServer(usize),
    /// Type the current profile's name (the system keyboard).
    RenameProfile,
    /// Remove the current profile (asked twice).
    RemoveProfile,
    Setting(Setting),
    /// The value at this index on the pick page.
    Choose(usize),
    /// Turn the installed mod at this index on or off.
    ToggleMod(usize),
    /// Install (or update) the platform's mod at this index.
    InstallMod(usize),
    /// Pick a mod's file on the device and install it.
    ImportMod,
    /// The page of the installed mod at this index.
    OpenMod(usize),
    /// Turn the open mod on or off.
    ToggleOpenMod,
    /// Remove the open mod (asked twice).
    RemoveMod,
    /// The open mod's setting at this index one step on (`true`) or back.
    ModStep(usize, bool),
    /// Look for a newer release.
    CheckUpdate,
    /// Clear one of the kept things (asked twice).
    Clear(Store),
    /// Check the game's files and download what is missing.
    CheckFiles,
    /// A page in the system's browser.
    Link(String),
    /// Make a new server (asked twice: the second tap agrees to the Minecraft EULA).
    CreateServer,
    /// Start or stop the server at this index.
    ToggleServer(usize),
    /// The page of the server at this index.
    OpenServer(usize),
    /// Start or stop the open server.
    ToggleOpenServer,
    /// The open server's web panel, in the system's browser.
    ServerPanel,
    /// The open server's folder.
    ServerFolder,
    /// Switch the open server's experiment at this index (`launcher_servers::EXPERIMENTS`).
    ServerExperiment(usize),
    /// The open server's files.
    ServerFiles,
    /// The folder above the one shown.
    FilesUp,
    /// An entry of the folder shown: a folder opens, a text file goes to the editor.
    FilesEntry(usize),
    /// The editor's file: save it, or read it again from the disk (dropping what was typed).
    FileSave,
    FileReload,
    /// The native mods' build: start it (after a second tap the first time), or stop it.
    NativeBuild,
    /// The page to install Rust from, for native mods.
    GetRust,
    /// An action on the open server's online player at this index.
    Player(usize, PlayerOp),
    /// An action on the open server's world.
    World(WorldOp),
}

/// What the Server page does to an online player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerOp {
    Heal,
    Feed,
    Kick,
    /// Asked twice.
    Ban,
}

impl PlayerOp {
    pub const ALL: [PlayerOp; 4] = [Self::Heal, Self::Feed, Self::Kick, Self::Ban];
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Heal => "horizon.launcher.server.heal",
            Self::Feed => "horizon.launcher.server.feed",
            Self::Kick => "horizon.launcher.server.kick",
            Self::Ban => "horizon.launcher.server.ban",
        }
    }
}

/// What the Server page does to the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldOp {
    Day,
    Night,
    Clear,
    Rain,
}

impl WorldOp {
    pub const ALL: [WorldOp; 4] = [Self::Day, Self::Night, Self::Clear, Self::Rain];
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Day => "horizon.launcher.server.day",
            Self::Night => "horizon.launcher.server.night",
            Self::Clear => "horizon.launcher.server.clear",
            Self::Rain => "horizon.launcher.server.rain",
        }
    }
}

/// What the Data page clears: each is made again when it is needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    /// Old logs and crash reports.
    Logs,
    /// Prepared resources, compiled mods and the like.
    Cache,
    /// What is left of the game files' download.
    Downloads,
}

/// A row of the Updates, Data and About pages: its text, what stands on its right, and what a tap
/// does.
#[derive(Clone, Debug, PartialEq)]
pub struct InfoLine {
    pub icon: &'static str,
    pub label: String,
    pub value: String,
    pub action: Option<Action>,
}

/// The open mod's page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModPage {
    pub name: String,
    /// "1.2 · WebAssembly · Author".
    pub detail: String,
    pub description: String,
    pub enabled: bool,
    pub settings: Vec<ModSettingLine>,
    /// Said where the settings would be, when the mod has none to show.
    pub settings_note: String,
    pub homepage: Option<String>,
    pub confirm_remove: bool,
}

/// One of a mod's settings: its label, its value, and how it changes.
#[derive(Clone, Debug, PartialEq)]
pub struct ModSettingLine {
    pub label: String,
    pub value: String,
    pub kind: ModSettingKind,
}

/// How a mod's setting is drawn and changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModSettingKind {
    /// A switch.
    Toggle(bool),
    /// A minus and a plus around the value.
    Step,
    /// A minus and a plus around a patch of this colour (`0xRRGGBB`).
    Color(u32),
}

/// An installed mod's row: its name, its line under it ("1.2 · WebAssembly"), and whether it is
/// on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModLine {
    pub name: String,
    pub detail: String,
    pub enabled: bool,
}

/// A platform mod's row: its name, its summary, and its button ("Install", "Installed"...), which
/// taps only when it installs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowseLine {
    pub name: String,
    pub summary: String,
    pub button: String,
    pub can_install: bool,
}

/// A server on the Servers page, already worded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerLine {
    pub name: String,
    /// "Running · 2 of 20 players · port 25565".
    pub detail: String,
    pub running: bool,
    /// "Start" or "Stop", and whether it can be pressed now (not while it starts).
    pub toggle: String,
    pub can_toggle: bool,
}

/// The open server on the Server page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenServer {
    pub name: String,
    pub detail: String,
    pub running: bool,
    pub toggle: String,
    pub can_toggle: bool,
    pub players: Vec<String>,
    /// The online player whose ban waits for a second tap.
    pub confirm_ban: Option<usize>,
    /// What the running game reports, worded: "TPS 20.0 · 95 % of ticks under 41 ms", "RAM 2.6 GB · CPU 426 %"...
    pub load: Vec<String>,
    /// The experiments: label and whether server.toml turns it on.
    pub experiments: Vec<(String, bool)>,
}

/// The open server's files (the Files and file pages).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilesView {
    /// The folder shown, from the server's folder ("" for itself).
    pub path: String,
    pub entries: Vec<FileRow>,
    /// Why the folder couldn't be listed.
    pub error: Option<String>,
    pub file: Option<FileEdit>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileRow {
    pub name: String,
    pub dir: bool,
    /// Its size and age, or that it isn't edited here.
    pub detail: String,
    /// A folder, or a file the editor opens.
    pub opens: bool,
}

/// The file in the editor: only the lines on screen (`launcher_text::TextEdit::visible`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileEdit {
    pub path: String,
    /// Line numbers (from 0) and the part of each line on screen.
    pub lines: Vec<(usize, String)>,
    /// The cursor's row and column on screen, when it is.
    pub cursor: Option<(usize, usize)>,
    /// The last check or save: "valid TOML", "saved · restart the server to apply"...
    pub status: String,
    pub status_ok: bool,
    pub dirty: bool,
    pub line_count: usize,
}

/// Where the last draw put the editor's text, in dp: its first character's corner, a character's width,
/// a row's height, and how many rows and columns show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TextGrid {
    x: f32,
    y: f32,
    char_w: f32,
    row_h: f32,
    rows: usize,
    cols: usize,
}

/// The native mods' build on the Mods page (a PC with native mods installed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NativeView {
    /// Where the build stands, in a line.
    pub line: String,
    /// More about it: why it failed, what to install, that native code isn't sandboxed.
    pub note: Option<String>,
    /// The button: build, build again, stop; none while nothing can be done.
    pub button: Option<String>,
    /// The button asks for a second tap (the first build: native code runs unsandboxed).
    pub confirm: bool,
    /// How far the build is, 0 to 1, while it runs.
    pub progress: Option<f32>,
    /// The compiler's last lines, after it failed.
    pub log: Vec<String>,
    /// Rust is missing: the button to its page shows.
    pub get_rust: bool,
}

/// The Servers and Server pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServersView {
    /// This platform runs servers (a PC with horizon-server): the sidebar lists the page.
    pub available: bool,
    pub lines: Vec<ServerLine>,
    /// A line over the list: horizon-server missing, a server being made.
    pub note: Option<String>,
    /// Whether a new server can be made now, and whether its EULA question waits for a second tap.
    pub can_create: bool,
    pub confirm_create: bool,
    pub open: Option<OpenServer>,
    pub files: Option<FilesView>,
}

/// What the launcher shows: the boot loop fills it from the account, the profile and the game's
/// settings files.
/// A server's profile as the Servers tab lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerProfileRow {
    pub address: String,
    /// Its line: the number of mods, or that their files are gone.
    pub detail: String,
    /// Its mods' files are in the cache: it can play.
    pub ready: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The account's name and kind (Microsoft, Ely.by, offline), already in the player's language.
    pub name: String,
    pub account_kind: String,
    /// The profile's name and its line under it ("Minecraft 26.3").
    pub profile: String,
    pub profile_detail: String,
    /// iOS: the signature row, already worded ("Re-sign in 5 d 3 h"), and whether that is under
    /// a day. `None` where nothing expires (Android, TrollStore).
    pub resign: Option<(String, bool)>,
    /// Each setting's value as shown; a setting left out is not listed (gyro only on Android,
    /// JIT only on iOS).
    pub values: Vec<(Setting, String)>,
    /// The settings drawn as a switch, and whether each is on.
    pub switches: Vec<(Setting, bool)>,
    /// Whether the touch layout is edited here (a phone; a PC has no touch controls to lay out).
    pub touch_layout: bool,
    /// The open mod's page, and the rows and text of the Updates, Data and About pages.
    pub mod_page: ModPage,
    pub info: Vec<InfoLine>,
    pub info_text: Vec<String>,
    /// Whether an account (or an offline name) plays: without one the header asks to sign in.
    pub signed_in: bool,
    /// The kept accounts (name, kind), the one that plays, and the one whose removal waits for a
    /// second tap.
    pub accounts: Vec<(String, String)>,
    pub current: Option<usize>,
    pub confirm_remove: Option<usize>,
    /// The profiles' names, the one that plays, and the edit page's state: the name as typed so
    /// far, whether it is being typed, whether the profile can be removed (not the main one) and
    /// whether its removal waits for a second tap.
    pub profiles: Vec<String>,
    pub profile_current: usize,
    pub profile_name: String,
    pub renaming: bool,
    pub profile_removable: bool,
    pub confirm_remove_profile: bool,
    /// The Servers tab's profiles, by address, and the one whose removal waits for a second tap.
    pub server_profiles: Vec<ServerProfileRow>,
    pub confirm_forget_server: Option<usize>,
    /// The app's version, whether game files are ready, and the files line ("Minecraft 26.3 · ready").
    pub version: String,
    pub files_ready: bool,
    pub files_line: String,
    /// The pick page's values as shown, and the chosen one.
    pub choices: Vec<String>,
    pub chosen: Option<usize>,
    /// The Mods page's rows, the platform's rows, and the platform page's note (loading, a
    /// failure, nothing there yet).
    pub mods: Vec<ModLine>,
    pub browse: Vec<BrowseLine>,
    pub browse_note: Option<String>,
    /// The servers of this computer.
    pub servers: ServersView,
    /// The native mods' build, when native mods are installed on a PC.
    pub native: Option<NativeView>,
}

/// A sign-in page (the boot screen's content), drawn in the launcher's look.
pub struct Flow {
    pub content: Content,
    pub focus: Option<ElyField>,
    /// A back arrow at the top (the method choice, when an account is kept to go back to).
    pub back: bool,
}

/// Where everything was drawn, in dp, with the action each place asks for.
#[derive(Clone, Debug, Default)]
struct Layout {
    density: f32,
    targets: Vec<(Action, Rect)>,
}

/// The launcher: its page, what it shows, and the layout the last draw made for taps.
pub struct LauncherScreen {
    page: Page,
    view: View,
    /// A short note over the foot ("Coming soon", "No log yet"), while the boot loop shows it.
    notice: Option<String>,
    /// A sign-in page over the pages, while the boot loop has one.
    flow: Option<Flow>,
    frame: RefCell<Layout>,
    /// How far the page is scrolled, in dp, and how far it can be (from the last draw).
    scroll: Cell<f32>,
    max_scroll: Cell<f32>,
    /// The page column and full pane the last draw laid out (`area_for`, `pane_for`).
    area: Cell<Rect>,
    pane: Cell<Rect>,
    /// The system's insets over the window, in physical pixels (left, top, right, bottom).
    insets: Cell<[f32; 4]>,
    /// The editor's text on the file page, from the last draw.
    text_grid: Cell<Option<TextGrid>>,
}

impl LauncherScreen {
    pub fn new(view: View) -> Self {
        Self {
            page: Page::Home,
            view,
            notice: None,
            flow: None,
            frame: RefCell::new(Layout::default()),
            scroll: Cell::new(0.0),
            max_scroll: Cell::new(0.0),
            area: Cell::new(Rect::default()),
            pane: Cell::new(Rect::default()),
            insets: Cell::new([0.0; 4]),
            text_grid: Cell::new(None),
        }
    }

    /// The editor's rows and columns on screen (the file page, after a draw).
    pub fn text_size(&self) -> Option<(usize, usize)> {
        self.text_grid.get().map(|g| (g.rows, g.cols))
    }

    /// The editor's row and column under `pos`, in the window's physical pixels.
    pub fn text_at(&self, pos: (f32, f32)) -> Option<(usize, usize)> {
        let g = self.text_grid.get()?;
        let density = self.frame.borrow().density;
        if density <= 0.0 {
            return None;
        }
        let (x, y) = (pos.0 / density - g.x, pos.1 / density - g.y);
        let width = g.cols as f32 * g.char_w;
        if x < -8.0 || y < 0.0 || x > width + 8.0 || y > g.rows as f32 * g.row_h {
            return None;
        }
        Some((
            (y / g.row_h) as usize,
            ((x.max(0.0) / g.char_w) + 0.5) as usize,
        ))
    }

    /// The system's insets over the window (left, top, right, bottom), in physical pixels: the
    /// safe area's edges where the window is the whole screen (iOS), zero elsewhere.
    pub fn set_insets(&self, insets: [f32; 4]) {
        self.insets.set(insets);
    }
    pub fn page(&self) -> Page {
        self.page
    }
    pub fn set_page(&mut self, page: Page) {
        if page != self.page {
            self.scroll.set(0.0);
        }
        self.page = page;
    }

    /// Scrolls the page by a finger's move of `dy` physical pixels (down: toward the top).
    pub fn scroll_by(&self, dy: f32) {
        let density = self.frame.borrow().density;
        if density <= 0.0 {
            return;
        }
        let to = (self.scroll.get() - dy / density).clamp(0.0, self.max_scroll.get());
        self.scroll.set(to);
    }

    /// Where a scrolled page's content starts.
    fn content_top(&self) -> f32 {
        self.area.get().y + 72.0 - self.scroll.get()
    }
    fn bar_bottom(&self) -> f32 {
        self.area.get().y + 57.0
    }
    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }
    pub fn view(&self) -> &View {
        &self.view
    }
    pub fn set_notice(&mut self, notice: Option<String>) {
        self.notice = notice;
    }
    pub fn set_flow(&mut self, flow: Option<Flow>) {
        self.flow = flow;
    }

    /// The physical pixels per dp for a window `width` by `height` physical pixels with the system's
    /// `scale`: a phone held upright gets about its own density (a 1080-pixel-wide phone, about
    /// 2.6), a PC's wide window the system's own scale; never less than one.
    pub fn density_for(width: f32, height: f32, scale: f32) -> f32 {
        let scale = scale.max(1.0);
        if width > height && width / scale >= WIDE_MIN {
            scale
        } else {
            (width / COLUMN_DP).max(1.0)
        }
    }

    /// The action at `pos`, in the window's physical pixels, from the last draw.
    pub fn click(&self, pos: (f32, f32)) -> Option<Action> {
        let frame = self.frame.borrow();
        if frame.density <= 0.0 {
            return None;
        }
        let at = (pos.0 / frame.density, pos.1 / frame.density);
        frame
            .targets
            .iter()
            .find(|(_, rect)| rect.contains(at))
            .map(|(action, _)| action.clone())
    }

    fn setting_value(&self, setting: Setting) -> Option<&str> {
        self.view
            .values
            .iter()
            .find(|(s, _)| *s == setting)
            .map(|(_, v)| v.as_str())
    }

    fn enabled_mods_count(&self) -> usize {
        self.view.mods.iter().filter(|m| m.enabled).count()
    }

    /// Draws the page on `ui` (already at the launcher's density, `Ui::set_density`).
    pub fn draw(&self, ui: &mut Ui) {
        // Set again by the file page's draw.
        self.text_grid.set(None);
        let mut targets = Vec::new();
        ui.rounded(0.0, 0.0, ui.w, ui.h, 0.0, palette::BG);
        let wide = wide(ui);
        let insets = self.insets.get().map(|px| px / ui.density);
        let pane = pane_for(ui, insets);
        let col = area_for(ui, insets);
        self.pane.set(pane);
        self.area.set(col);
        // A wide window lists the top pages in its sidebar: they have no back arrow.
        let top = |back: Action| (!wide).then_some(back);
        // A page with a bar scrolls under it: its content first, then the bar over it, whose
        // targets come first so a row scrolled under the bar never takes its taps.
        let (bar, scrollable_no_bar) = match (&self.flow, self.page) {
            (Some(flow), _) => {
                draw_flow(ui, pane, col, flow, &mut targets);
                (None, false)
            }
            (None, Page::Home) if wide => {
                let bottom = self.draw_home_wide(ui, &mut targets);
                (None, bottom > 0.0)
            }
            (None, Page::Home) => {
                self.draw_home(ui, &mut targets);
                (None, false)
            }
            (None, Page::Settings) => {
                self.draw_settings(ui, &mut targets);
                (
                    Some(("horizon.launcher.settings", top(Action::Back))),
                    false,
                )
            }
            (None, Page::Accounts) => {
                self.draw_accounts(ui, &mut targets);
                let back = if wide {
                    Some(Action::Open(Page::Settings))
                } else {
                    Some(Action::Back)
                };
                (Some(("horizon.launcher.accounts", back)), false)
            }
            (None, Page::Profiles) => {
                self.draw_profiles(ui, &mut targets);
                (
                    Some(("horizon.launcher.profiles", top(Action::Back))),
                    false,
                )
            }
            (None, Page::ServerProfiles) => {
                self.draw_server_profiles(ui, &mut targets);
                (
                    Some(("horizon.launcher.profiles", top(Action::Back))),
                    false,
                )
            }
            (None, Page::EditProfile) => {
                self.draw_edit_profile(ui, &mut targets);
                (
                    Some((
                        "horizon.launcher.profile.edit",
                        Some(Action::Open(Page::Profiles)),
                    )),
                    false,
                )
            }
            (None, Page::Mods) => {
                self.draw_mods(ui, &mut targets);
                (Some(("horizon.launcher.mods", top(Action::Back))), false)
            }
            (None, Page::BrowseMods) => {
                self.draw_browse(ui, &mut targets);
                (
                    Some(("horizon.launcher.browse", Some(Action::Open(Page::Mods)))),
                    false,
                )
            }
            (None, Page::Mod) => {
                self.draw_mod(ui, &mut targets);
                (
                    Some(("horizon.launcher.mods.page", Some(Action::Open(Page::Mods)))),
                    false,
                )
            }
            (None, page @ (Page::Updates | Page::Data | Page::About)) => {
                self.draw_info(ui, &mut targets);
                let title = match page {
                    Page::Updates => Setting::Updates,
                    Page::Data => Setting::Data,
                    _ => Setting::About,
                };
                (
                    Some((title.label_key(), Some(Action::Open(Page::Settings)))),
                    false,
                )
            }
            (None, Page::Servers) => {
                self.draw_servers(ui, &mut targets);
                (Some(("horizon.launcher.servers", top(Action::Back))), false)
            }
            (None, Page::Server) => {
                self.draw_server(ui, &mut targets);
                (
                    Some((
                        "horizon.launcher.server.page",
                        Some(Action::Open(Page::Servers)),
                    )),
                    false,
                )
            }
            (None, Page::ServerFiles) => {
                self.draw_files(ui, &mut targets);
                (
                    Some(("horizon.launcher.files", Some(Action::Open(Page::Server)))),
                    false,
                )
            }
            (None, Page::ServerFile) => {
                self.draw_file(ui, &mut targets);
                (
                    Some((
                        "horizon.launcher.files.edit",
                        Some(Action::Open(Page::ServerFiles)),
                    )),
                    false,
                )
            }
            (None, Page::Pick(setting)) => {
                self.draw_pick(ui, &mut targets);
                // The settings page, not home, is where its back arrow goes.
                (
                    Some((setting.label_key(), Some(Action::Open(Page::Settings)))),
                    false,
                )
            }
        };
        let bar_bottom = self.bar_bottom();
        if let Some((title, back)) = bar {
            let bottom = targets
                .iter()
                .map(|(_, r)| r.y + r.h)
                .fold(0.0f32, f32::max)
                + self.scroll.get();
            self.max_scroll
                .set((bottom + MARGIN.max(insets[3]) - ui.h).max(0.0));
            if self.scroll.get() > self.max_scroll.get() {
                self.scroll.set(self.max_scroll.get());
            }
            let content = std::mem::take(&mut targets);
            let bar_x = if wide { pane.x } else { 0.0 };
            let bar_w = if wide { pane.w } else { ui.w };
            ui.rounded(bar_x, 0.0, bar_w, bar_bottom, 0.0, palette::BG);
            top_bar(
                ui,
                pane,
                col,
                &lang::get(title),
                back.is_some(),
                &mut targets,
            );
            if let (Some(last), Some(back)) = (targets.last_mut(), back) {
                last.0 = back;
            }
            targets.extend(content.into_iter().filter(|(_, r)| r.y + r.h > bar_bottom));
        } else if scrollable_no_bar {
            let bottom = targets
                .iter()
                .map(|(_, r)| r.y + r.h)
                .fold(0.0f32, f32::max)
                + self.scroll.get();
            self.max_scroll
                .set((bottom + 24.0 + insets[3] - ui.h).max(0.0));
            if self.scroll.get() > self.max_scroll.get() {
                self.scroll.set(self.max_scroll.get());
            }
        } else {
            self.max_scroll.set(0.0);
            self.scroll.set(0.0);
        }
        if wide {
            self.draw_sidebar(ui, &mut targets);
        }
        if let Some(note) = &self.notice {
            let lines = wrap(ui, Face::Regular, 13.0, note, col.w - 48.0);
            let text_w = lines
                .iter()
                .map(|line| ui.measure(Face::Regular, 13.0, line))
                .fold(0.0f32, f32::max);
            let (nw, nh) = (text_w + 32.0, lines.len() as f32 * 19.0 + 17.0);
            let (x, y) = (
                col.x + (col.w - nw) / 2.0,
                col.y + col.h - ROW - GAP - 64.0 - GAP - 8.0 - nh,
            );
            ui.rounded(x, y, nw, nh, 14.0, palette::SURFACE_2);
            ui.border(x, y, nw, nh, 14.0, palette::BORDER_STRONG);
            for (i, line) in lines.iter().enumerate() {
                let ty = y + 8.0 + i as f32 * 19.0;
                ui.text(Face::Regular, 13.0, x + 16.0, ty, palette::TEXT, line);
            }
        }
        *self.frame.borrow_mut() = Layout {
            density: ui.density,
            targets,
        };
    }

    fn draw_home(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        // The header: the account and the two buttons on its right.
        let head = 60.0;
        let avatar = 40.0;
        let ay = col.y + (head - avatar) / 2.0;
        ui.rounded(col.x, ay, avatar, avatar, 10.0, palette::ACTIVE);
        ui.border(col.x, ay, avatar, avatar, 10.0, palette::BORDER_STRONG);
        ui.icon(
            "launcher/user",
            col.x + 9.0,
            ay + 9.0,
            22.0,
            palette::ACCENT,
        );
        if self.view.signed_in {
            ui.rounded(col.x + 31.0, ay + 31.0, 9.0, 9.0, 4.5, palette::BG);
            ui.rounded(col.x + 32.5, ay + 32.5, 6.0, 6.0, 3.0, palette::STATUS_OK);
        }
        let tx = col.x + avatar + 12.0;
        let button = 40.0;
        let settings = Rect::new(
            col.x + col.w - button,
            col.y + (head - button) / 2.0,
            button,
            button,
        );
        let accounts = Rect::new(settings.x - button - 6.0, settings.y, button, button);
        let room = (accounts.x - tx - 8.0).max(40.0);
        let (name, kind) = if self.view.signed_in {
            (self.view.name.clone(), self.view.account_kind.clone())
        } else {
            (
                lang::get("horizon.launcher.no_account"),
                lang::get("horizon.launcher.no_account.hint"),
            )
        };
        let name = first_line(ui, Face::SemiBold, 16.0, &name, room);
        let kind = first_line(ui, Face::Regular, 12.0, &kind, room);
        ui.text(Face::SemiBold, 16.0, tx, col.y + 9.0, palette::TEXT, &name);
        ui.text(Face::Regular, 12.0, tx, col.y + 33.0, palette::MUTED, &kind);
        let plate = Rect::new(col.x, col.y, accounts.x - col.x - 4.0, head);
        targets.push((
            if self.view.signed_in || !self.view.accounts.is_empty() {
                Action::Open(Page::Accounts)
            } else {
                Action::AddAccount
            },
            plate,
        ));
        for (rect, icon, action) in [
            (accounts, "launcher/accounts", Action::AddAccount),
            (settings, "launcher/settings", Action::Open(Page::Settings)),
        ] {
            ui.rounded(rect.x, rect.y, rect.w, rect.h, 10.0, palette::SURFACE);
            ui.border(rect.x, rect.y, rect.w, rect.h, 10.0, palette::BORDER);
            ui.icon(icon, rect.x + 10.0, rect.y + 10.0, 20.0, palette::TEXT);
            targets.push((action, rect));
        }
        let mut y = col.y + head + 4.0;
        ui.rounded(0.0, y, ui.w, 1.0, 0.0, palette::BORDER);
        y += 12.0;

        // Compact Magnetite status card with the geometric brand watermark.
        let hero_h = 74.0;
        let hero = Rect::new(col.x, y, col.w, hero_h);
        ui.rounded(hero.x, hero.y, hero.w, hero.h, 14.0, palette::SURFACE);
        fill_gradient(ui, hero, palette::HERO_GLOW, palette::HERO_GLOW_END);
        ui.border(hero.x, hero.y, hero.w, hero.h, 14.0, palette::BORDER_STRONG);
        ui.icon(
            "launcher/brand",
            hero.x + hero.w - 64.0,
            hero.y + 7.0,
            56.0,
            palette::WATERMARK,
        );
        let dot_color = if self.view.files_ready {
            palette::STATUS_OK
        } else {
            palette::STATUS_WARN
        };
        ui.rounded(hero.x + 14.0, hero.y + 18.0, 7.0, 7.0, 3.5, dot_color);
        let ver_line = format!(
            "Magnetite {} · {}",
            self.view.version, self.view.profile_detail
        );
        ui.text(
            Face::Mono,
            11.0,
            hero.x + 28.0,
            hero.y + 13.0,
            palette::MUTED,
            &ver_line,
        );
        let status_text = if self.view.files_line.is_empty() {
            lang::get("horizon.launcher.home.hero")
        } else {
            self.view.files_line.clone()
        };
        let status_text = first_line(ui, Face::Medium, 14.0, &status_text, hero.w - 86.0);
        ui.text(
            Face::Medium,
            14.0,
            hero.x + 14.0,
            hero.y + 39.0,
            palette::TEXT,
            &status_text,
        );
        y += hero_h + 12.0;

        // The rows.
        let mods_val = if self.view.mods.is_empty() {
            None
        } else {
            Some(lang::tr(
                "horizon.launcher.mods.count",
                &[&self.enabled_mods_count()],
            ))
        };
        for (icon, key, val, action) in [
            (
                "launcher/mods",
                "horizon.launcher.mods",
                mods_val.as_deref(),
                Action::Open(Page::Mods),
            ),
            (
                "launcher/controls",
                "horizon.launcher.controls",
                None,
                Action::Controls,
            ),
            (
                "launcher/share",
                "horizon.launcher.share_log",
                None,
                Action::ShareLog,
            ),
            (
                "launcher/folder",
                "horizon.launcher.open_folder",
                None,
                Action::OpenFolder,
            ),
        ] {
            if action == Action::Controls && !self.view.touch_layout {
                continue;
            }
            let rect = Rect::new(col.x, y, col.w, ROW);
            row_card(ui, rect, icon, &lang::get(key), val, true, false);
            targets.push((action, rect));
            y += ROW + GAP;
        }
        // iOS: the time left on the app's signature.
        if let Some((left, soon)) = &self.view.resign {
            let rect = Rect::new(col.x, y, col.w, ROW);
            row_card(ui, rect, "launcher/clock", left, None, false, false);
            if *soon {
                ui.border(rect.x, rect.y, rect.w, rect.h, 12.0, palette::STATUS_WARN);
            }
        }
        // The foot: the profile and Play.
        let play = Rect::new(col.x, col.y + col.h - ROW, col.w, ROW);
        let card = Rect::new(col.x, play.y - GAP - 64.0, col.w, 64.0);
        self.profile_card(ui, card, false, targets);
        play_button(ui, play, targets);
    }

    /// The profile's card: its name and line; a tap picks another, its pencil edits it.
    fn profile_card(
        &self,
        ui: &mut Ui,
        card: Rect,
        inset: bool,
        targets: &mut Vec<(Action, Rect)>,
    ) {
        let pick_hover = hovered(ui, card);
        let fill = if inset {
            if pick_hover {
                palette::SURFACE_2
            } else {
                palette::INSET
            }
        } else if pick_hover {
            palette::SURFACE_2
        } else {
            palette::SURFACE
        };
        let border = if pick_hover {
            palette::BORDER_STRONG
        } else {
            palette::BORDER
        };
        ui.rounded(card.x, card.y, card.w, card.h, 12.0, fill);
        ui.border(card.x, card.y, card.w, card.h, 12.0, border);
        ui.rounded(
            card.x + 12.0,
            card.y + 13.0,
            36.0,
            36.0,
            9.0,
            palette::SURFACE_2,
        );
        ui.icon(
            "launcher/profile",
            card.x + 20.0,
            card.y + 21.0,
            20.0,
            palette::ACCENT,
        );
        let edit = Rect::new(card.x + card.w - 48.0, card.y + 10.0, 40.0, 42.0);
        let text_room = (edit.x - (card.x + 58.0) - 28.0).max(60.0);
        let pname = first_line(ui, Face::Medium, 14.0, &self.view.profile, text_room);
        let pdetail = first_line(ui, Face::Mono, 11.5, &self.view.profile_detail, text_room);
        ui.text(
            Face::Medium,
            14.0,
            card.x + 58.0,
            card.y + 11.0,
            palette::TEXT,
            &pname,
        );
        ui.text(
            Face::Mono,
            11.5,
            card.x + 58.0,
            card.y + 33.0,
            palette::MUTED,
            &pdetail,
        );
        let pick = Rect::new(card.x, card.y, card.w - 52.0, card.h);
        ui.icon(
            "launcher/expand",
            pick.x + pick.w - 26.0,
            card.y + 21.0,
            18.0,
            palette::MUTED,
        );
        if hovered(ui, edit) {
            ui.rounded(edit.x, edit.y, edit.w, edit.h, 8.0, palette::HOVER);
        }
        ui.icon(
            "launcher/edit",
            edit.x + 10.0,
            edit.y + 11.0,
            20.0,
            palette::TEXT,
        );
        targets.push((Action::Open(Page::EditProfile), edit));
        targets.push((Action::Open(Page::Profiles), pick));
    }

    /// A wide window's home: Hero card with Magnetite watermark + Launch Dock, and Bento grid.
    fn draw_home_wide(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) -> f32 {
        let col = self.area.get();
        let mut y = col.y - self.scroll.get();

        // ---- Hero Card ----
        let hero_h = 264.0;
        let hero = Rect::new(col.x, y, col.w, hero_h);
        ui.rounded(hero.x, hero.y, hero.w, hero.h, 16.0, palette::SURFACE);
        fill_gradient(ui, hero, palette::HERO_GLOW, palette::HERO_GLOW_END);
        ui.border(hero.x, hero.y, hero.w, hero.h, 16.0, palette::BORDER_STRONG);

        // Large Magnetite geometric M watermark inside the right side of the Hero card, clear of top chips.
        let wm_size = 148.0;
        ui.icon(
            "launcher/brand",
            hero.x + hero.w - wm_size - 24.0,
            hero.y + 44.0,
            wm_size,
            palette::WATERMARK,
        );

        let pad = 24.0;
        // Top status strip inside Hero.
        let status_label = if self.view.files_line.is_empty() {
            self.view.profile_detail.clone()
        } else {
            self.view.files_line.clone()
        };
        let status_text = first_line(
            ui,
            Face::Mono,
            11.5,
            &status_label,
            (hero.w - 220.0).max(120.0),
        );
        let pill_w = ui.measure(Face::Mono, 11.5, &status_text) + 34.0;
        let pill = Rect::new(hero.x + pad, hero.y + pad, pill_w, 26.0);
        ui.rounded(pill.x, pill.y, pill.w, pill.h, 13.0, palette::SURFACE_2);
        ui.border(pill.x, pill.y, pill.w, pill.h, 13.0, palette::BORDER);
        let dot_color = if self.view.files_ready {
            palette::STATUS_OK
        } else {
            palette::STATUS_WARN
        };
        ui.rounded(pill.x + 10.0, pill.y + 9.5, 7.0, 7.0, 3.5, dot_color);
        ui.text(
            Face::Mono,
            11.5,
            pill.x + 23.0,
            pill.y + 4.5,
            palette::TEXT,
            &status_text,
        );

        // Right-side technical badges on wide screens.
        if hero.w >= 620.0 {
            let mut rx = hero.x + hero.w - pad;
            let mods_badge = lang::tr("horizon.launcher.mods.count", &[&self.enabled_mods_count()]);
            let chips = [
                Some(mods_badge),
                self.setting_value(Setting::GraphicsApi).map(str::to_owned),
            ];
            for chip in chips.into_iter().flatten() {
                let cw = ui.measure(Face::Mono, 11.5, &chip) + 20.0;
                rx -= cw;
                if rx <= pill.x + pill.w + 16.0 {
                    break;
                }
                ui.rounded(rx, pill.y, cw, 26.0, 8.0, palette::SURFACE_2);
                ui.border(rx, pill.y, cw, 26.0, 8.0, palette::BORDER);
                ui.text(
                    Face::Mono,
                    11.5,
                    rx + 10.0,
                    pill.y + 4.5,
                    palette::MUTED,
                    &chip,
                );
                rx -= 8.0;
            }
        }

        // Hero title & profile summary.
        let ty = hero.y + 70.0;
        ui.text(
            Face::Mono,
            11.0,
            hero.x + pad,
            ty,
            palette::ACCENT,
            "MAGNETITE ENGINE · RUST",
        );
        ui.text(
            Face::SemiBold,
            26.0,
            hero.x + pad,
            ty + 22.0,
            palette::TEXT,
            &lang::get("horizon.launcher.home.hero"),
        );
        let sub = format!("{} · {}", self.view.profile, self.view.profile_detail);
        let sub = first_line(ui, Face::Regular, 13.5, &sub, (hero.w - 230.0).max(160.0));
        ui.text(
            Face::Regular,
            13.5,
            hero.x + pad,
            ty + 62.0,
            palette::MUTED,
            &sub,
        );

        // Integrated Launch Dock at the foot of the Hero card.
        let dock_top = hero.y + hero.h - 20.0 - 60.0;
        ui.rounded(
            hero.x + pad,
            dock_top - 14.0,
            hero.w - 2.0 * pad,
            1.0,
            0.0,
            palette::BORDER,
        );
        let play_w = (hero.w * 0.28).clamp(170.0, 224.0);
        let card = Rect::new(
            hero.x + pad,
            dock_top,
            hero.w - 2.0 * pad - play_w - 12.0,
            60.0,
        );
        self.profile_card(ui, card, true, targets);
        play_button(
            ui,
            Rect::new(card.x + card.w + 12.0, dock_top, play_w, 60.0),
            targets,
        );
        y += hero_h + 18.0;

        // ---- Bento Grid: What's New + Quick Mods & Environment ----
        let two_col = col.w >= TWO_COL_MIN;
        let left_w = if two_col {
            ((col.w - 16.0) * 0.58).round()
        } else {
            col.w
        };
        let right_w = if two_col {
            col.w - 16.0 - left_w
        } else {
            col.w
        };
        let right_x = if two_col {
            col.x + left_w + 16.0
        } else {
            col.x
        };

        // Left card: Release notes (sized tightly to content, never an empty box).
        let news_title = lang::tr("horizon.launcher.news.title", &[&self.view.version]);
        let news_raw = lang::get("horizon.launcher.news");
        let items: Vec<&str> = news_raw
            .split('\n')
            .filter(|s| !s.trim().is_empty())
            .collect();
        let mut ny = y + 58.0;
        let mut wrapped_items = Vec::with_capacity(items.len());
        for item in &items {
            let lines = wrap(ui, Face::Regular, 13.5, item, left_w - 58.0);
            ny += (lines.len().max(1) as f32) * 20.0 + 10.0;
            wrapped_items.push(lines);
        }
        let news_h = (ny - y + 12.0).max(160.0);
        let news = Rect::new(col.x, y, left_w, news_h);
        ui.rounded(news.x, news.y, news.w, news.h, 16.0, palette::SURFACE);
        ui.border(news.x, news.y, news.w, news.h, 16.0, palette::BORDER);
        ui.text(
            Face::SemiBold,
            15.5,
            news.x + 20.0,
            news.y + 18.0,
            palette::TEXT,
            &news_title,
        );
        let v_badge = format!("v{}", self.view.version);
        let vbw = ui.measure(Face::Mono, 11.0, &v_badge) + 16.0;
        ui.rounded(
            news.x + news.w - 20.0 - vbw,
            news.y + 17.0,
            vbw,
            22.0,
            6.0,
            palette::ACTIVE,
        );
        ui.text(
            Face::Mono,
            11.0,
            news.x + news.w - 20.0 - vbw + 8.0,
            news.y + 20.0,
            palette::ACCENT,
            &v_badge,
        );
        let mut iy = news.y + 56.0;
        for lines in wrapped_items {
            ui.rounded(news.x + 22.0, iy + 7.0, 6.0, 6.0, 2.0, palette::ACCENT);
            for line in lines {
                ui.text(
                    Face::Regular,
                    13.5,
                    news.x + 38.0,
                    iy,
                    palette::MUTED,
                    &line,
                );
                iy += 20.0;
            }
            iy += 10.0;
        }

        // Right column: Mods card + Launch setup card.
        let mut ry = if two_col { y } else { y + news_h + 16.0 };

        // Mods snapshot card.
        let preview_mods = self.view.mods.len().min(2);
        let mods_body_h = if preview_mods > 0 {
            preview_mods as f32 * 52.0
        } else {
            46.0
        };
        let mods_h = 54.0 + mods_body_h + 16.0 + 40.0 + 18.0;
        let mods_card = Rect::new(right_x, ry, right_w, mods_h);
        ui.rounded(
            mods_card.x,
            mods_card.y,
            mods_card.w,
            mods_card.h,
            16.0,
            palette::SURFACE,
        );
        ui.border(
            mods_card.x,
            mods_card.y,
            mods_card.w,
            mods_card.h,
            16.0,
            palette::BORDER,
        );
        ui.text(
            Face::SemiBold,
            15.0,
            mods_card.x + 18.0,
            mods_card.y + 17.0,
            palette::TEXT,
            &lang::get("horizon.launcher.mods"),
        );
        let open_all = lang::get("horizon.launcher.home.open_all");
        let oaw = ui.measure(Face::Regular, 12.0, &open_all);
        let open_rect = Rect::new(
            mods_card.x + mods_card.w - 18.0 - oaw - 14.0,
            mods_card.y + 12.0,
            oaw + 14.0,
            30.0,
        );
        let open_ink = if hovered(ui, open_rect) {
            palette::TEXT
        } else {
            palette::MUTED
        };
        ui.text(
            Face::Regular,
            12.0,
            open_rect.x + 4.0,
            open_rect.y + 6.0,
            open_ink,
            &open_all,
        );
        targets.push((Action::Open(Page::Mods), open_rect));

        let mut my = mods_card.y + 52.0;
        if preview_mods == 0 {
            let empty_lines = wrap(
                ui,
                Face::Regular,
                12.5,
                &lang::get("horizon.launcher.mods.browse_hint"),
                right_w - 36.0,
            );
            for line in empty_lines.into_iter().take(2) {
                ui.text(
                    Face::Regular,
                    12.5,
                    mods_card.x + 18.0,
                    my,
                    palette::MUTED,
                    &line,
                );
                my += 18.0;
            }
            my = mods_card.y + 52.0 + mods_body_h;
        } else {
            for (i, m) in self.view.mods.iter().take(2).enumerate() {
                let row = Rect::new(mods_card.x + 16.0, my, right_w - 32.0, 44.0);
                let fill = if hovered(ui, row) {
                    palette::HOVER
                } else {
                    palette::SURFACE_2
                };
                ui.rounded(row.x, row.y, row.w, row.h, 10.0, fill);
                let mname = first_line(ui, Face::Medium, 13.0, &m.name, row.w - 40.0);
                ui.text(
                    Face::Medium,
                    13.0,
                    row.x + 12.0,
                    row.y + 5.0,
                    palette::TEXT,
                    &mname,
                );
                let mdet = first_line(ui, Face::Mono, 11.0, &m.detail, row.w - 40.0);
                ui.text(
                    Face::Mono,
                    11.0,
                    row.x + 12.0,
                    row.y + 23.0,
                    palette::MUTED,
                    &mdet,
                );
                let dot = if m.enabled {
                    palette::STATUS_OK
                } else {
                    palette::DIM
                };
                ui.rounded(row.x + row.w - 18.0, row.y + 18.0, 7.0, 7.0, 3.5, dot);
                targets.push((Action::OpenMod(i), row));
                my += 52.0;
            }
        }
        let browse_btn = Rect::new(mods_card.x + 16.0, my + 8.0, right_w - 32.0, 40.0);
        let bfill = if hovered(ui, browse_btn) {
            palette::SURFACE_2
        } else {
            palette::INSET
        };
        ui.rounded(
            browse_btn.x,
            browse_btn.y,
            browse_btn.w,
            browse_btn.h,
            10.0,
            bfill,
        );
        ui.border(
            browse_btn.x,
            browse_btn.y,
            browse_btn.w,
            browse_btn.h,
            10.0,
            palette::BORDER,
        );
        let blabel = lang::get("horizon.launcher.mods.browse");
        ui.text_centered(
            Face::Medium,
            13.0,
            browse_btn.x + browse_btn.w / 2.0,
            browse_btn.y + 10.0,
            palette::TEXT,
            &blabel,
        );
        targets.push((Action::Open(Page::BrowseMods), browse_btn));
        ry += mods_h + 14.0;

        // Environment summary card.
        let env_h = 114.0;
        let env = Rect::new(right_x, ry, right_w, env_h);
        ui.rounded(env.x, env.y, env.w, env.h, 16.0, palette::SURFACE);
        ui.border(env.x, env.y, env.w, env.h, 16.0, palette::BORDER);
        ui.text(
            Face::SemiBold,
            14.5,
            env.x + 18.0,
            env.y + 15.0,
            palette::TEXT,
            &lang::get("horizon.launcher.home.env"),
        );
        let cfg_label = lang::get("horizon.launcher.home.configure");
        let clw = ui.measure(Face::Regular, 12.0, &cfg_label);
        let cfg_rect = Rect::new(
            env.x + env.w - 18.0 - clw - 8.0,
            env.y + 10.0,
            clw + 8.0,
            30.0,
        );
        ui.text(
            Face::Regular,
            12.0,
            cfg_rect.x + 4.0,
            cfg_rect.y + 6.0,
            if hovered(ui, cfg_rect) {
                palette::TEXT
            } else {
                palette::MUTED
            },
            &cfg_label,
        );
        targets.push((Action::Open(Page::Settings), cfg_rect));

        let tile_w = (env.w - 32.0 - 10.0) / 2.0;
        for (idx, (setting, fallback)) in [(Setting::GraphicsApi, "Авто"), (Setting::FpsLimit, "—")]
            .into_iter()
            .enumerate()
        {
            let tx = env.x + 16.0 + idx as f32 * (tile_w + 10.0);
            let tile = Rect::new(tx, env.y + 46.0, tile_w, 52.0);
            ui.rounded(tile.x, tile.y, tile.w, tile.h, 10.0, palette::SURFACE_2);
            let lbl = first_line(
                ui,
                Face::Regular,
                11.0,
                &lang::get(setting.label_key()),
                tile.w - 20.0,
            );
            let val = first_line(
                ui,
                Face::Mono,
                12.5,
                self.setting_value(setting).unwrap_or(fallback),
                tile.w - 20.0,
            );
            ui.text(
                Face::Regular,
                11.0,
                tile.x + 10.0,
                tile.y + 7.0,
                palette::DIM,
                &lbl,
            );
            ui.text(
                Face::Mono,
                12.5,
                tile.x + 10.0,
                tile.y + 25.0,
                palette::TEXT,
                &val,
            );
            targets.push((Action::Setting(setting), tile));
        }

        (news.y + news.h).max(env.y + env.h)
    }

    /// A wide window's sidebar: brand header, account plate, navigation, game folder and log.
    fn draw_sidebar(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        ui.rounded(0.0, 0.0, SIDEBAR, ui.h, 0.0, palette::SIDEBAR);
        ui.rounded(SIDEBAR, 0.0, 1.0, ui.h, 0.0, palette::BORDER);
        let (x, w) = (16.0, SIDEBAR - 32.0);
        let mut y = 20.0;

        // Brand mark + title + version.
        ui.rounded(x, y, 34.0, 34.0, 8.0, palette::SURFACE_2);
        ui.border(x, y, 34.0, 34.0, 8.0, palette::BORDER);
        ui.icon("launcher/brand", x + 7.0, y + 7.0, 20.0, palette::TEXT);
        ui.text(
            Face::SemiBold,
            15.0,
            x + 44.0,
            y + 1.0,
            palette::TEXT,
            "Magnetite",
        );
        let v_text = first_line(
            ui,
            Face::Mono,
            11.0,
            &format!("v{}", self.view.version),
            w - 44.0,
        );
        ui.text(Face::Mono, 11.0, x + 44.0, y + 20.0, palette::DIM, &v_text);
        y += 50.0;

        // The account: its plate opens the kept accounts, the people button signs another in.
        let plate = Rect::new(x, y, w, 60.0);
        let plate_hover = hovered(ui, plate);
        ui.rounded(
            plate.x,
            plate.y,
            plate.w,
            plate.h,
            12.0,
            if plate_hover {
                palette::SURFACE_2
            } else {
                palette::SURFACE
            },
        );
        ui.border(
            plate.x,
            plate.y,
            plate.w,
            plate.h,
            12.0,
            if plate_hover {
                palette::BORDER_STRONG
            } else {
                palette::BORDER
            },
        );
        ui.rounded(
            plate.x + 10.0,
            plate.y + 12.0,
            36.0,
            36.0,
            9.0,
            palette::ACTIVE,
        );
        ui.icon(
            "launcher/user",
            plate.x + 18.0,
            plate.y + 20.0,
            20.0,
            palette::ACCENT,
        );
        if self.view.signed_in {
            ui.rounded(
                plate.x + 38.0,
                plate.y + 40.0,
                9.0,
                9.0,
                4.5,
                palette::SURFACE,
            );
            ui.rounded(
                plate.x + 39.5,
                plate.y + 41.5,
                6.0,
                6.0,
                3.0,
                palette::STATUS_OK,
            );
        }
        let (name, kind) = if self.view.signed_in {
            (self.view.name.clone(), self.view.account_kind.clone())
        } else {
            (
                lang::get("horizon.launcher.no_account"),
                lang::get("horizon.launcher.no_account.hint"),
            )
        };
        let room = plate.w - 56.0 - 40.0;
        let name = first_line(ui, Face::Medium, 13.5, &name, room);
        ui.text(
            Face::Medium,
            13.5,
            plate.x + 56.0,
            plate.y + 11.0,
            palette::TEXT,
            &name,
        );
        let kind = first_line(ui, Face::Regular, 11.5, &kind, room);
        ui.text(
            Face::Regular,
            11.5,
            plate.x + 56.0,
            plate.y + 32.0,
            palette::MUTED,
            &kind,
        );
        let add = Rect::new(plate.x + plate.w - 38.0, plate.y + 11.0, 32.0, 38.0);
        if hovered(ui, add) {
            ui.rounded(add.x, add.y, add.w, add.h, 8.0, palette::HOVER);
        }
        ui.icon(
            "launcher/accounts",
            add.x + 6.0,
            add.y + 9.0,
            20.0,
            palette::MUTED,
        );
        targets.push((Action::AddAccount, add));
        targets.push((
            if self.view.signed_in || !self.view.accounts.is_empty() {
                Action::Open(Page::Accounts)
            } else {
                Action::AddAccount
            },
            plate,
        ));
        y += 60.0 + 18.0;

        let current = match self.page {
            Page::Home => 0,
            Page::Mods | Page::BrowseMods | Page::Mod => 1,
            Page::Profiles | Page::EditProfile | Page::ServerProfiles => 2,
            Page::Servers | Page::Server | Page::ServerFiles | Page::ServerFile => 4,
            Page::Settings
            | Page::Pick(_)
            | Page::Accounts
            | Page::Updates
            | Page::Data
            | Page::About => 3,
        };
        let mut entries = vec![
            ("launcher/play", "horizon.launcher.home", Page::Home, 0),
            ("launcher/mods", "horizon.launcher.mods", Page::Mods, 1),
            (
                "launcher/profile",
                "horizon.launcher.profiles",
                Page::Profiles,
                2,
            ),
        ];
        if self.view.servers.available {
            entries.push((
                "launcher/graphics",
                "horizon.launcher.servers",
                Page::Servers,
                4,
            ));
        }
        entries.push((
            "launcher/settings",
            "horizon.launcher.settings",
            Page::Settings,
            3,
        ));
        let enabled_mods = self.enabled_mods_count();
        for (icon, key, page, i) in entries {
            let rect = Rect::new(x, y, w, 42.0);
            let on = i == current && self.flow.is_none();
            let over = hovered(ui, rect);
            if on {
                ui.rounded(rect.x, rect.y, rect.w, rect.h, 9.0, palette::ACTIVE);
                ui.rounded(rect.x, rect.y + 10.0, 3.0, 22.0, 1.5, palette::ACCENT);
            } else if over {
                ui.rounded(rect.x, rect.y, rect.w, rect.h, 9.0, palette::HOVER);
            }
            let icon_ink = if on {
                palette::ACCENT
            } else if over {
                palette::TEXT
            } else {
                palette::MUTED
            };
            let text_ink = if on || over {
                palette::TEXT
            } else {
                palette::MUTED
            };
            ui.icon(icon, rect.x + 12.0, rect.y + 11.0, 20.0, icon_ink);
            let face = if on { Face::Medium } else { Face::Regular };
            ui.text(
                face,
                14.0,
                rect.x + 42.0,
                rect.y + 10.5,
                text_ink,
                &lang::get(key),
            );
            if page == Page::Mods && enabled_mods > 0 {
                let count = enabled_mods.to_string();
                let cw = ui.measure(Face::Mono, 11.0, &count) + 12.0;
                ui.rounded(
                    rect.x + rect.w - 10.0 - cw,
                    rect.y + 11.0,
                    cw,
                    20.0,
                    6.0,
                    palette::ACTIVE,
                );
                ui.text(
                    Face::Mono,
                    11.0,
                    rect.x + rect.w - 10.0 - cw + 6.0,
                    rect.y + 13.0,
                    palette::ACCENT,
                    &count,
                );
            }
            targets.push((Action::Open(page), rect));
            y += 42.0 + 4.0;
        }

        // The foot: the game folder and the log.
        let mut fy = ui.h - 20.0 - 2.0 * 38.0;
        ui.rounded(x, fy - 12.0, w, 1.0, 0.0, palette::BORDER);
        for (icon, key, action) in [
            (
                "launcher/folder",
                "horizon.launcher.open_folder",
                Action::OpenFolder,
            ),
            (
                "launcher/share",
                "horizon.launcher.share_log",
                Action::ShareLog,
            ),
        ] {
            let rect = Rect::new(x, fy, w, 38.0);
            let over = hovered(ui, rect);
            if over {
                ui.rounded(rect.x, rect.y, rect.w, rect.h, 8.0, palette::HOVER);
            }
            let ink = if over { palette::TEXT } else { palette::MUTED };
            ui.icon(icon, rect.x + 12.0, rect.y + 10.0, 18.0, ink);
            ui.text(
                Face::Regular,
                13.0,
                rect.x + 40.0,
                rect.y + 9.5,
                ink,
                &lang::get(key),
            );
            targets.push((action, rect));
            fy += 38.0;
        }
    }

    fn draw_accounts(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let two_col = wide(ui) && col.w >= TWO_COL_MIN;
        let gap = 14.0;
        let card_w = if two_col { (col.w - gap) / 2.0 } else { col.w };
        let row_h = 74.0;

        for (i, (name, kind)) in self.view.accounts.iter().enumerate() {
            let (cx, cy) = if two_col {
                (
                    col.x + (i % 2) as f32 * (card_w + gap),
                    y + (i / 2) as f32 * (row_h + gap),
                )
            } else {
                (col.x, y + i as f32 * (row_h + GAP))
            };
            let rect = Rect::new(cx, cy, card_w, row_h);
            let is_cur = self.view.current == Some(i);
            let over = hovered_below(ui, rect, bar_bottom);
            ui.rounded(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if over {
                    palette::SURFACE_2
                } else {
                    palette::SURFACE
                },
            );
            ui.border(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if is_cur || over {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            ui.rounded(
                rect.x + 14.0,
                rect.y + 16.0,
                42.0,
                42.0,
                10.0,
                if is_cur {
                    palette::ACTIVE
                } else {
                    palette::SURFACE_2
                },
            );
            ui.icon(
                "launcher/user",
                rect.x + 24.0,
                rect.y + 26.0,
                22.0,
                if is_cur {
                    palette::ACCENT
                } else {
                    palette::TEXT
                },
            );
            if is_cur {
                ui.rounded(
                    rect.x + 48.0,
                    rect.y + 50.0,
                    9.0,
                    9.0,
                    4.5,
                    palette::SURFACE,
                );
                ui.rounded(
                    rect.x + 49.5,
                    rect.y + 51.5,
                    6.0,
                    6.0,
                    3.0,
                    palette::STATUS_OK,
                );
            }
            let remove = Rect::new(rect.x + rect.w - 48.0, rect.y + 15.0, 38.0, 44.0);
            let right_reserve = if self.view.confirm_remove == Some(i) {
                120.0
            } else if is_cur {
                86.0
            } else {
                56.0
            };
            let room = (rect.w - 68.0 - right_reserve).max(60.0);
            let dname = first_line(ui, Face::SemiBold, 15.0, name, room);
            let dkind = first_line(ui, Face::Regular, 12.0, kind, room);
            ui.text(
                Face::SemiBold,
                15.0,
                rect.x + 68.0,
                rect.y + 15.0,
                palette::TEXT,
                &dname,
            );
            ui.text(
                Face::Regular,
                12.0,
                rect.x + 68.0,
                rect.y + 39.0,
                palette::MUTED,
                &dkind,
            );

            if self.view.confirm_remove == Some(i) {
                let ask = lang::get("horizon.launcher.accounts.remove_confirm");
                let aw = ui.measure(Face::Medium, 12.5, &ask);
                let ask_rect =
                    Rect::new(rect.x + rect.w - aw - 32.0, rect.y + 20.0, aw + 20.0, 34.0);
                ui.rounded(
                    ask_rect.x,
                    ask_rect.y,
                    ask_rect.w,
                    ask_rect.h,
                    14.0,
                    palette::DANGER,
                );
                ui.text(
                    Face::Medium,
                    12.5,
                    ask_rect.x + 10.0,
                    ask_rect.y + 7.5,
                    palette::ON_ACCENT,
                    &ask,
                );
                targets.push((Action::RemoveAccount(i), ask_rect));
            } else {
                if hovered_below(ui, remove, bar_bottom) {
                    ui.rounded(remove.x, remove.y, remove.w, remove.h, 9.0, palette::HOVER);
                }
                ui.icon(
                    "launcher/delete",
                    remove.x + 9.0,
                    remove.y + 12.0,
                    20.0,
                    palette::MUTED,
                );
                targets.push((Action::RemoveAccount(i), remove));
                if is_cur {
                    ui.icon(
                        "launcher/check",
                        remove.x - 28.0,
                        remove.y + 12.0,
                        20.0,
                        palette::ACCENT,
                    );
                }
            }
            targets.push((Action::PickAccount(i), rect));
        }

        let rows = if self.view.accounts.is_empty() {
            0
        } else if two_col {
            self.view.accounts.len().div_ceil(2)
        } else {
            self.view.accounts.len()
        };
        y += rows as f32 * (row_h + if two_col { gap } else { GAP });

        let add = Rect::new(col.x, y, col.w, ROW);
        let add_hover = hovered_below(ui, add, bar_bottom);
        row_card(
            ui,
            add,
            "launcher/add",
            &lang::get("horizon.launcher.accounts.add"),
            None,
            false,
            add_hover,
        );
        targets.push((Action::AddAccount, add));
    }

    /// The profiles' tabs: the player's own profiles and the servers' ones. Returns the y below.
    fn draw_profile_tabs(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>, y: f32) -> f32 {
        let col = self.area.get();
        let bar_bottom = self.bar_bottom();
        let mut x = col.x;
        for (key, page) in [
            ("horizon.launcher.profiles.tab.own", Page::Profiles),
            (
                "horizon.launcher.profiles.tab.servers",
                Page::ServerProfiles,
            ),
        ] {
            let label = lang::get(key);
            let w = ui.measure(Face::Medium, 13.5, &label) + 32.0;
            let tab = Rect::new(x, y, w, 34.0);
            let on = self.page == page;
            let over = hovered_below(ui, tab, bar_bottom);
            ui.rounded(
                tab.x,
                tab.y,
                tab.w,
                tab.h,
                10.0,
                if on {
                    palette::ACTIVE
                } else if over {
                    palette::HOVER
                } else {
                    palette::SURFACE
                },
            );
            ui.border(
                tab.x,
                tab.y,
                tab.w,
                tab.h,
                10.0,
                if on {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            ui.text(
                Face::Medium,
                13.5,
                tab.x + 16.0,
                tab.y + 7.0,
                if on { palette::ACCENT } else { palette::TEXT },
                &label,
            );
            targets.push((Action::Open(page), tab));
            x += w + 8.0;
        }
        y + 34.0 + 16.0
    }

    /// The Servers tab: each server's profile, which plays it at once, and forgetting one.
    fn draw_server_profiles(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        y = self.draw_profile_tabs(ui, targets, y);
        let bar_bottom = self.bar_bottom();
        if self.view.server_profiles.is_empty() {
            self.note_lines(ui, &lang::get("horizon.launcher.profiles.servers.empty"), y);
            return;
        }
        for (i, row) in self.view.server_profiles.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, ROW + 8.0);
            let over = hovered_below(ui, rect, bar_bottom);
            let forget = Rect::new(rect.x + rect.w - 46.0, rect.y + 8.0, 40.0, rect.h - 16.0);
            row_card(
                ui,
                rect,
                "launcher/play",
                "",
                None,
                false,
                over && row.ready,
            );
            let room = rect.w - 48.0 - 56.0;
            let name = first_line(ui, Face::Medium, 14.5, &row.address, room);
            ui.text(
                Face::Medium,
                14.5,
                rect.x + 48.0,
                rect.y + 9.0,
                if row.ready {
                    palette::TEXT
                } else {
                    palette::MUTED
                },
                &name,
            );
            let detail = first_line(ui, Face::Mono, 11.5, &row.detail, room);
            ui.text(
                Face::Mono,
                11.5,
                rect.x + 48.0,
                rect.y + 33.0,
                palette::MUTED,
                &detail,
            );
            let asking = self.view.confirm_forget_server == Some(i);
            if asking {
                ui.rounded(forget.x, forget.y, forget.w, forget.h, 8.0, palette::HOVER);
            }
            ui.icon(
                "launcher/delete",
                forget.x + 11.0,
                forget.y + (forget.h - 18.0) / 2.0,
                18.0,
                if asking {
                    palette::ACCENT
                } else {
                    palette::MUTED
                },
            );
            targets.push((Action::ForgetServer(i), forget));
            if row.ready {
                targets.push((Action::PlayServer(i), rect));
            }
            y += ROW + 8.0 + GAP;
        }
        self.note_lines(
            ui,
            &lang::get("horizon.launcher.profiles.servers.hint"),
            y + 6.0,
        );
    }

    fn draw_profiles(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        y = self.draw_profile_tabs(ui, targets, y);
        let bar_bottom = self.bar_bottom();
        let wide = wide(ui);

        if wide && col.w >= TWO_COL_MIN {
            let cols = if col.w >= 940.0 { 3 } else { 2 };
            let gap = 14.0;
            let card_w = (col.w - gap * (cols - 1) as f32) / cols as f32;
            let card_h = 154.0;
            let active_lbl = lang::get("horizon.launcher.profiles.active");
            let edit_lbl = lang::get("horizon.launcher.profiles.edit_short");

            for (i, name) in self.view.profiles.iter().enumerate() {
                let cx = col.x + (i % cols) as f32 * (card_w + gap);
                let cy = y + (i / cols) as f32 * (card_h + gap);
                let rect = Rect::new(cx, cy, card_w, card_h);
                let is_cur = self.view.profile_current == i;
                let over = hovered_below(ui, rect, bar_bottom);

                ui.rounded(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    14.0,
                    if over {
                        palette::SURFACE_2
                    } else {
                        palette::SURFACE
                    },
                );
                ui.border(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    14.0,
                    if is_cur || over {
                        palette::BORDER_STRONG
                    } else {
                        palette::BORDER
                    },
                );

                // Top icon box + active badge.
                ui.rounded(
                    rect.x + 16.0,
                    rect.y + 16.0,
                    40.0,
                    40.0,
                    10.0,
                    if is_cur {
                        palette::ACTIVE
                    } else {
                        palette::SURFACE_2
                    },
                );
                ui.icon(
                    "launcher/profile",
                    rect.x + 26.0,
                    rect.y + 26.0,
                    20.0,
                    if is_cur {
                        palette::ACCENT
                    } else {
                        palette::TEXT
                    },
                );
                if is_cur {
                    let bw = ui.measure(Face::Mono, 11.0, &active_lbl) + 20.0;
                    let badge = Rect::new(rect.x + rect.w - 16.0 - bw, rect.y + 16.0, bw, 24.0);
                    ui.rounded(badge.x, badge.y, badge.w, badge.h, 12.0, palette::ACTIVE);
                    ui.text(
                        Face::Mono,
                        11.0,
                        badge.x + 10.0,
                        badge.y + 4.0,
                        palette::ACCENT,
                        &active_lbl,
                    );
                }

                // Name + detail.
                let pname = first_line(ui, Face::SemiBold, 15.5, name, rect.w - 32.0);
                ui.text(
                    Face::SemiBold,
                    15.5,
                    rect.x + 16.0,
                    rect.y + 68.0,
                    palette::TEXT,
                    &pname,
                );
                let pdet = first_line(
                    ui,
                    Face::Mono,
                    11.5,
                    &self.view.profile_detail,
                    rect.w - 32.0,
                );
                ui.text(
                    Face::Mono,
                    11.5,
                    rect.x + 16.0,
                    rect.y + 92.0,
                    palette::MUTED,
                    &pdet,
                );

                // Bottom separator + edit action.
                let foot_y = rect.y + rect.h - 40.0;
                ui.rounded(
                    rect.x + 16.0,
                    foot_y,
                    rect.w - 32.0,
                    1.0,
                    0.0,
                    palette::BORDER,
                );
                let ew = ui.measure(Face::Medium, 12.0, &edit_lbl) + 36.0;
                let edit = Rect::new(rect.x + rect.w - 12.0 - ew, foot_y + 5.0, ew, 30.0);
                if hovered_below(ui, edit, bar_bottom) {
                    ui.rounded(edit.x, edit.y, edit.w, edit.h, 8.0, palette::HOVER);
                }
                ui.text(
                    Face::Medium,
                    12.0,
                    edit.x + 8.0,
                    edit.y + 6.0,
                    palette::TEXT,
                    &edit_lbl,
                );
                ui.icon(
                    "launcher/edit",
                    edit.x + edit.w - 22.0,
                    edit.y + 7.0,
                    15.0,
                    palette::MUTED,
                );
                targets.push((Action::EditProfile(i), edit));
                targets.push((Action::PickProfile(i), rect));
            }

            // New profile card in the next grid slot.
            let n = self.view.profiles.len();
            let nx = col.x + (n % cols) as f32 * (card_w + gap);
            let ny = y + (n / cols) as f32 * (card_h + gap);
            let add = Rect::new(nx, ny, card_w, card_h);
            let add_hover = hovered_below(ui, add, bar_bottom);
            ui.rounded(
                add.x,
                add.y,
                add.w,
                add.h,
                14.0,
                if add_hover {
                    palette::SURFACE_2
                } else {
                    palette::INSET
                },
            );
            ui.border(
                add.x,
                add.y,
                add.w,
                add.h,
                14.0,
                if add_hover {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            ui.rounded(
                add.x + (add.w - 40.0) / 2.0,
                add.y + 42.0,
                40.0,
                40.0,
                14.0,
                palette::SURFACE_2,
            );
            ui.icon(
                "launcher/add",
                add.x + (add.w - 20.0) / 2.0,
                add.y + 52.0,
                20.0,
                palette::ACCENT,
            );
            let new_lbl = lang::get("horizon.launcher.profiles.new");
            ui.text_centered(
                Face::Medium,
                14.0,
                add.x + add.w / 2.0,
                add.y + 96.0,
                palette::TEXT,
                &new_lbl,
            );
            targets.push((Action::NewProfile, add));
            return;
        }

        // Compact phone list.
        for (i, name) in self.view.profiles.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, ROW);
            let is_cur = self.view.profile_current == i;
            ui.rounded(rect.x, rect.y, rect.w, rect.h, 12.0, palette::SURFACE);
            ui.border(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                12.0,
                if is_cur {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            ui.icon(
                "launcher/profile",
                rect.x + 16.0,
                rect.y + (rect.h - 20.0) / 2.0,
                20.0,
                if is_cur {
                    palette::ACCENT
                } else {
                    palette::TEXT
                },
            );
            let edit = Rect::new(rect.x + rect.w - 46.0, rect.y + 6.0, 40.0, rect.h - 12.0);
            let room = rect.w - 52.0 - if is_cur { 78.0 } else { 52.0 };
            let pname = first_line(ui, Face::Medium, 14.5, name, room);
            ui.text(
                Face::Medium,
                14.5,
                rect.x + 48.0,
                rect.y + (rect.h - 21.0) / 2.0,
                palette::TEXT,
                &pname,
            );
            if is_cur {
                ui.icon(
                    "launcher/check",
                    edit.x - 24.0,
                    rect.y + (rect.h - 18.0) / 2.0,
                    18.0,
                    palette::ACCENT,
                );
            }
            ui.icon(
                "launcher/edit",
                edit.x + 11.0,
                edit.y + (edit.h - 18.0) / 2.0,
                18.0,
                palette::MUTED,
            );
            targets.push((Action::EditProfile(i), edit));
            targets.push((Action::PickProfile(i), rect));
            y += ROW + GAP;
        }
        let add = Rect::new(col.x, y, col.w, ROW);
        row_card(
            ui,
            add,
            "launcher/add",
            &lang::get("horizon.launcher.profiles.new"),
            None,
            false,
            false,
        );
        targets.push((Action::NewProfile, add));
    }

    fn draw_mods(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let two_col = wide(ui) && col.w >= TWO_COL_MIN;

        if two_col {
            let gap = 14.0;
            let cw = (col.w - gap) / 2.0;
            let ch = 76.0;
            for (idx, (icon, title_key, hint_key, accent_box, action)) in [
                (
                    "launcher/download",
                    "horizon.launcher.mods.browse",
                    "horizon.launcher.mods.browse_hint",
                    true,
                    Action::Open(Page::BrowseMods),
                ),
                (
                    "launcher/add",
                    "horizon.launcher.mods.import",
                    "horizon.launcher.mods.import_hint",
                    false,
                    Action::ImportMod,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let rect = Rect::new(col.x + idx as f32 * (cw + gap), y, cw, ch);
                let over = hovered_below(ui, rect, bar_bottom);
                ui.rounded(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    14.0,
                    if over {
                        palette::SURFACE_2
                    } else {
                        palette::SURFACE
                    },
                );
                ui.border(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    14.0,
                    if over {
                        palette::BORDER_STRONG
                    } else {
                        palette::BORDER
                    },
                );
                ui.rounded(
                    rect.x + 16.0,
                    rect.y + 16.0,
                    44.0,
                    44.0,
                    10.0,
                    if accent_box {
                        palette::ACTIVE
                    } else {
                        palette::SURFACE_2
                    },
                );
                ui.icon(
                    icon,
                    rect.x + 27.0,
                    rect.y + 27.0,
                    22.0,
                    if accent_box {
                        palette::ACCENT
                    } else {
                        palette::TEXT
                    },
                );
                let room = rect.w - 74.0 - 32.0;
                let t = first_line(ui, Face::Medium, 15.0, &lang::get(title_key), room);
                let h = first_line(ui, Face::Regular, 12.0, &lang::get(hint_key), room);
                ui.text(
                    Face::Medium,
                    15.0,
                    rect.x + 74.0,
                    rect.y + 16.0,
                    palette::TEXT,
                    &t,
                );
                ui.text(
                    Face::Regular,
                    12.0,
                    rect.x + 74.0,
                    rect.y + 40.0,
                    palette::MUTED,
                    &h,
                );
                ui.icon(
                    "launcher/next",
                    rect.x + rect.w - 30.0,
                    rect.y + 29.0,
                    18.0,
                    palette::MUTED,
                );
                targets.push((action, rect));
            }
            y += ch + 18.0;
        } else {
            let find = Rect::new(col.x, y, col.w, ROW);
            row_card(
                ui,
                find,
                "launcher/download",
                &lang::get("horizon.launcher.mods.browse"),
                None,
                true,
                hovered_below(ui, find, bar_bottom),
            );
            targets.push((Action::Open(Page::BrowseMods), find));
            y += ROW + GAP;
            let import = Rect::new(col.x, y, col.w, ROW);
            row_card(
                ui,
                import,
                "launcher/add",
                &lang::get("horizon.launcher.mods.import"),
                None,
                true,
                hovered_below(ui, import, bar_bottom),
            );
            targets.push((Action::ImportMod, import));
            y += ROW + 14.0;
        }

        if self.view.mods.is_empty() {
            let empty_lines = wrap(
                ui,
                Face::Regular,
                13.5,
                &lang::get("horizon.launcher.mods.empty"),
                (col.w - 64.0).min(520.0),
            );
            let box_h = 114.0 + empty_lines.len() as f32 * 20.0;
            let card = Rect::new(col.x, y, col.w, box_h);
            ui.rounded(card.x, card.y, card.w, card.h, 16.0, palette::SURFACE);
            ui.border(card.x, card.y, card.w, card.h, 16.0, palette::BORDER);
            let badge_x = card.x + (card.w - 52.0) / 2.0;
            ui.rounded(badge_x, card.y + 28.0, 52.0, 52.0, 12.0, palette::SURFACE_2);
            ui.border(badge_x, card.y + 28.0, 52.0, 52.0, 12.0, palette::BORDER);
            ui.icon(
                "launcher/brand",
                badge_x + 12.0,
                card.y + 40.0,
                28.0,
                palette::ACCENT,
            );
            let mut ty = card.y + 96.0;
            for line in empty_lines {
                ui.text_centered(
                    Face::Regular,
                    13.5,
                    card.x + card.w / 2.0,
                    ty,
                    palette::MUTED,
                    &line,
                );
                ty += 20.0;
            }
            targets.push((Action::None, card));
            return;
        }

        for line in wrap(
            ui,
            Face::Regular,
            13.0,
            &lang::get("horizon.launcher.mods.hint"),
            col.w,
        ) {
            ui.text(Face::Regular, 13.0, col.x + 2.0, y, palette::MUTED, &line);
            y += 19.0;
        }
        y += 10.0;
        if let Some(native) = &self.view.native {
            y = self.draw_native(ui, targets, native, y) + 14.0;
        }

        let gap = 12.0;
        let card_w = if two_col { (col.w - gap) / 2.0 } else { col.w };
        let row_h = 68.0;
        for (i, m) in self.view.mods.iter().enumerate() {
            let (cx, cy) = if two_col {
                (
                    col.x + (i % 2) as f32 * (card_w + gap),
                    y + (i / 2) as f32 * (row_h + gap),
                )
            } else {
                (col.x, y + i as f32 * (row_h + GAP))
            };
            let rect = Rect::new(cx, cy, card_w, row_h);
            let over = hovered_below(ui, rect, bar_bottom);
            ui.rounded(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if over {
                    palette::SURFACE_2
                } else {
                    palette::SURFACE
                },
            );
            ui.border(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if over {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            let room = rect.w - 16.0 - 74.0;
            let name = first_line(ui, Face::Medium, 15.0, &m.name, room);
            ui.text(
                Face::Medium,
                15.0,
                rect.x + 16.0,
                rect.y + 13.0,
                palette::TEXT,
                &name,
            );
            let detail = first_line(ui, Face::Mono, 11.5, &m.detail, room);
            ui.text(
                Face::Mono,
                11.5,
                rect.x + 16.0,
                rect.y + 38.0,
                palette::MUTED,
                &detail,
            );
            switch(ui, rect.x + rect.w - 62.0, rect.y + 20.0, m.enabled);
            let end = Rect::new(rect.x + rect.w - 78.0, rect.y, 78.0, rect.h);
            targets.push((Action::ToggleMod(i), end));
            targets.push((Action::OpenMod(i), rect));
        }
    }

    /// One installed mod: its name and what it says of itself, on or off, its settings, its page
    /// and removing it.
    fn draw_mod(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let page = &self.view.mod_page;
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        for line in wrap(ui, Face::SemiBold, 21.0, &page.name, col.w) {
            ui.text(Face::SemiBold, 21.0, col.x, y, palette::TEXT, &line);
            y += 28.0;
        }
        for line in wrap(ui, Face::Mono, 12.0, &page.detail, col.w) {
            ui.text(Face::Mono, 12.0, col.x, y, palette::MUTED, &line);
            y += 18.0;
        }
        y += 8.0;
        for line in page.description.lines() {
            for line in wrap(ui, Face::Regular, 14.0, line, col.w) {
                ui.text(Face::Regular, 14.0, col.x, y, palette::TEXT, &line);
                y += 20.0;
            }
        }
        y += 14.0;
        let on = Rect::new(col.x, y, col.w, ROW);
        row_card(
            ui,
            on,
            "launcher/mods",
            &lang::get("horizon.launcher.mods.enabled"),
            None,
            false,
            hovered_below(ui, on, bar_bottom),
        );
        switch(
            ui,
            on.x + on.w - 62.0,
            on.y + (ROW - 28.0) / 2.0,
            page.enabled,
        );
        targets.push((Action::ToggleOpenMod, on));
        y += ROW + 20.0;
        ui.text(
            Face::Mono,
            11.5,
            col.x + 4.0,
            y,
            palette::MUTED,
            &lang::get("horizon.launcher.mods.settings"),
        );
        y += 24.0;
        let row_h = 52.0;
        for (i, setting) in page.settings.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, row_h);
            let over = hovered_below(ui, rect, bar_bottom);
            ui.rounded(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                12.0,
                if over {
                    palette::SURFACE_2
                } else {
                    palette::SURFACE
                },
            );
            ui.border(rect.x, rect.y, rect.w, rect.h, 12.0, palette::BORDER);
            let control = (ui.measure(Face::Medium, 13.0, &setting.value) + 108.0)
                .max(160.0)
                .min(rect.w * 0.64);
            let room = match setting.kind {
                ModSettingKind::Toggle(_) => rect.w - 16.0 - 78.0,
                _ => rect.w - 16.0 - control - 8.0,
            };
            let label = first_line(ui, Face::Regular, 14.0, &setting.label, room);
            ui.text(
                Face::Regular,
                14.0,
                rect.x + 16.0,
                rect.y + 16.0,
                palette::TEXT,
                &label,
            );
            if let ModSettingKind::Toggle(on) = setting.kind {
                switch(ui, rect.x + rect.w - 62.0, rect.y + 12.0, on);
                targets.push((Action::ModStep(i, true), rect));
            } else {
                let side = 40.0;
                let left = Rect::new(rect.x + rect.w - control, rect.y + 6.0, side, side);
                let right = Rect::new(rect.x + rect.w - side - 6.0, rect.y + 6.0, side, side);
                for (r, icon, forward) in [
                    (left, "launcher/back", false),
                    (right, "launcher/next", true),
                ] {
                    ui.rounded(
                        r.x,
                        r.y,
                        r.w,
                        r.h,
                        9.0,
                        if hovered_below(ui, r, bar_bottom) {
                            palette::ACTIVE
                        } else {
                            palette::SURFACE_2
                        },
                    );
                    ui.icon(icon, r.x + 10.0, r.y + 10.0, 20.0, palette::TEXT);
                    targets.push((Action::ModStep(i, forward), r));
                }
                let (from, to) = (left.x + left.w + 4.0, right.x - 4.0);
                if let ModSettingKind::Color(rgb) = setting.kind {
                    let patch = Rect::new((from + to) / 2.0 - 18.0, rect.y + 14.0, 36.0, 24.0);
                    ui.rounded(
                        patch.x,
                        patch.y,
                        patch.w,
                        patch.h,
                        6.0,
                        crate::hud::rgba((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255),
                    );
                    ui.border(
                        patch.x,
                        patch.y,
                        patch.w,
                        patch.h,
                        6.0,
                        palette::BORDER_STRONG,
                    );
                } else {
                    let value = first_line(ui, Face::Mono, 12.5, &setting.value, to - from);
                    let vw = ui.measure(Face::Mono, 12.5, &value);
                    ui.text(
                        Face::Mono,
                        12.5,
                        (from + to - vw) / 2.0,
                        rect.y + 17.0,
                        palette::TEXT,
                        &value,
                    );
                }
            }
            y += row_h + GAP;
        }
        if page.settings.is_empty() {
            for line in wrap(ui, Face::Regular, 13.0, &page.settings_note, col.w) {
                ui.text(Face::Regular, 13.0, col.x + 2.0, y, palette::MUTED, &line);
                y += 19.0;
            }
        }
        y += 12.0;
        if let Some(url) = &page.homepage {
            let rect = Rect::new(col.x, y, col.w, ROW);
            row_card(
                ui,
                rect,
                "launcher/link",
                &lang::get("horizon.launcher.mods.homepage"),
                None,
                true,
                hovered_below(ui, rect, bar_bottom),
            );
            targets.push((Action::Link(url.clone()), rect));
            y += ROW + GAP;
        }
        let rect = Rect::new(col.x, y, col.w, ROW);
        let key = if page.confirm_remove {
            "horizon.launcher.profile.remove_confirm"
        } else {
            "horizon.launcher.mods.remove"
        };
        row_card(
            ui,
            rect,
            "launcher/delete",
            &lang::get(key),
            None,
            false,
            hovered_below(ui, rect, bar_bottom),
        );
        if page.confirm_remove {
            ui.border(rect.x, rect.y, rect.w, rect.h, 12.0, palette::DANGER);
        }
        targets.push((Action::RemoveMod, rect));
    }

    /// The Updates, Data and About pages: some text, then rows.
    fn draw_info(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        for text in &self.view.info_text {
            for line in wrap(ui, Face::Regular, 14.0, text, col.w) {
                ui.text(Face::Regular, 14.0, col.x + 2.0, y, palette::MUTED, &line);
                y += 20.0;
            }
            y += 8.0;
        }
        if !self.view.info_text.is_empty() {
            y += 8.0;
        }
        for line in &self.view.info {
            let rect = Rect::new(col.x, y, col.w, ROW);
            let vw = ui.measure(Face::Mono, 12.5, &line.value);
            let room = rect.w - 52.0 - vw - 44.0;
            let label = first_line(ui, Face::Regular, 15.0, &line.label, room);
            let value = (!line.value.is_empty()).then_some(line.value.as_str());
            let over = line.action.is_some() && hovered_below(ui, rect, bar_bottom);
            row_card(
                ui,
                rect,
                line.icon,
                &label,
                value,
                line.action.is_some(),
                over,
            );
            targets.push((line.action.clone().unwrap_or(Action::None), rect));
            y += ROW + GAP;
        }
    }

    fn draw_browse(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        if let Some(note) = &self.view.browse_note {
            for line in wrap(ui, Face::Regular, 14.0, note, col.w) {
                ui.text(Face::Regular, 14.0, col.x + 2.0, y, palette::MUTED, &line);
                y += 20.0;
            }
            y += 12.0;
        }
        let two_col = wide(ui) && col.w >= TWO_COL_MIN;
        let gap = 12.0;
        let card_w = if two_col { (col.w - gap) / 2.0 } else { col.w };
        let row_h = 72.0;
        for (i, m) in self.view.browse.iter().enumerate() {
            let (cx, cy) = if two_col {
                (
                    col.x + (i % 2) as f32 * (card_w + gap),
                    y + (i / 2) as f32 * (row_h + gap),
                )
            } else {
                (col.x, y + i as f32 * (row_h + GAP))
            };
            let rect = Rect::new(cx, cy, card_w, row_h);
            let over = m.can_install && hovered_below(ui, rect, bar_bottom);
            ui.rounded(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if over {
                    palette::SURFACE_2
                } else {
                    palette::SURFACE
                },
            );
            ui.border(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                14.0,
                if over {
                    palette::BORDER_STRONG
                } else {
                    palette::BORDER
                },
            );
            let bw = ui.measure(Face::Medium, 12.5, &m.button) + 24.0;
            let room = rect.w - 16.0 - bw - 26.0;
            let name = first_line(ui, Face::Medium, 15.0, &m.name, room);
            ui.text(
                Face::Medium,
                15.0,
                rect.x + 16.0,
                rect.y + 14.0,
                palette::TEXT,
                &name,
            );
            let summary = first_line(ui, Face::Regular, 12.0, &m.summary, room);
            ui.text(
                Face::Regular,
                12.0,
                rect.x + 16.0,
                rect.y + 39.0,
                palette::MUTED,
                &summary,
            );
            let button = Rect::new(rect.x + rect.w - bw - 14.0, rect.y + 20.0, bw, 32.0);
            let (fill, ink) = if m.can_install {
                (
                    if over {
                        palette::ACCENT_HOVER
                    } else {
                        palette::ACCENT
                    },
                    palette::ON_ACCENT,
                )
            } else {
                (palette::SURFACE_2, palette::MUTED)
            };
            ui.rounded(button.x, button.y, button.w, button.h, 12.0, fill);
            ui.text(
                Face::Medium,
                12.5,
                button.x + 12.0,
                button.y + 7.0,
                ink,
                &m.button,
            );
            if m.can_install {
                targets.push((Action::InstallMod(i), rect));
            }
        }
    }

    /// Muted text wrapped to the column; returns the y under it.
    /// The native mods' build card at `y`; returns where it ends.
    fn draw_native(
        &self,
        ui: &mut Ui,
        targets: &mut Vec<(Action, Rect)>,
        native: &NativeView,
        y: f32,
    ) -> f32 {
        let col = self.area.get();
        let bar_bottom = self.bar_bottom();
        let room = col.w - 32.0;
        let note = native
            .note
            .as_deref()
            .map(|text| wrap(ui, Face::Regular, 12.5, text, room))
            .unwrap_or_default();
        let log: Vec<String> = native
            .log
            .iter()
            .map(|line| first_line(ui, Face::Mono, 11.0, line, room))
            .collect();
        let buttons = native.button.is_some() || native.get_rust;
        let h = 52.0
            + note.len() as f32 * 18.0
            + if native.progress.is_some() { 18.0 } else { 0.0 }
            + if log.is_empty() {
                0.0
            } else {
                log.len() as f32 * 15.0 + 10.0
            }
            + if buttons { 52.0 } else { 0.0 };
        let rect = Rect::new(col.x, y, col.w, h);
        card(ui, rect, false);
        let x = rect.x + 16.0;
        let mut ty = rect.y + 14.0;
        ui.text(
            Face::Medium,
            12.0,
            x,
            ty,
            palette::MUTED,
            &lang::get("horizon.launcher.native.title"),
        );
        ty += 20.0;
        ui.text(
            Face::Medium,
            14.5,
            x,
            ty,
            palette::TEXT,
            &first_line(ui, Face::Medium, 14.5, &native.line, room),
        );
        ty += 24.0;
        if let Some(done) = native.progress {
            ui.rounded(x, ty, room, 6.0, 3.0, palette::SURFACE_2);
            ui.rounded(
                x,
                ty,
                room * done.clamp(0.0, 1.0),
                6.0,
                3.0,
                palette::ACCENT,
            );
            ty += 18.0;
        }
        for line in note {
            ui.text(Face::Regular, 12.5, x, ty, palette::MUTED, &line);
            ty += 18.0;
        }
        if !log.is_empty() {
            ty += 4.0;
            for line in &log {
                ui.text(Face::Mono, 11.0, x, ty, palette::DIM, line);
                ty += 15.0;
            }
            ty += 6.0;
        }
        let mut bx = x;
        if let Some(label) = &native.button {
            let w = ui.measure(Face::Medium, 12.5, label) + 24.0;
            let button = Rect::new(bx, ty + 4.0, w, 32.0);
            if native.confirm {
                ui.rounded(
                    button.x,
                    button.y,
                    button.w,
                    button.h,
                    10.0,
                    palette::DANGER,
                );
                ui.text(
                    Face::Medium,
                    12.5,
                    button.x + 12.0,
                    button.y + 7.0,
                    palette::ON_ACCENT,
                    label,
                );
            } else {
                draw_text_button(
                    ui,
                    button,
                    label,
                    true,
                    true,
                    hovered_below(ui, button, bar_bottom),
                );
            }
            targets.push((Action::NativeBuild, button));
            bx += w + 8.0;
        }
        if native.get_rust {
            let label = lang::get("horizon.launcher.native.get_rust");
            let w = ui.measure(Face::Medium, 12.5, &label) + 24.0;
            let button = Rect::new(bx, ty + 4.0, w, 32.0);
            draw_text_button(
                ui,
                button,
                &label,
                true,
                false,
                hovered_below(ui, button, bar_bottom),
            );
            targets.push((Action::GetRust, button));
        }
        rect.y + rect.h
    }

    fn note_lines(&self, ui: &mut Ui, text: &str, mut y: f32) -> f32 {
        let col = self.area.get();
        for line in wrap(ui, Face::Regular, 14.0, text, col.w) {
            ui.text(Face::Regular, 14.0, col.x + 2.0, y, palette::MUTED, &line);
            y += 20.0;
        }
        y + 12.0
    }

    fn draw_servers(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let servers = &self.view.servers;
        if let Some(note) = &servers.note {
            y = self.note_lines(ui, note, y);
        }
        if servers.confirm_create {
            y = self.note_lines(ui, &lang::get("horizon.launcher.servers.eula"), y);
        }
        let rect = Rect::new(col.x, y, col.w, ROW);
        if servers.confirm_create {
            confirm_row(
                ui,
                rect,
                &lang::get("horizon.launcher.servers.create_confirm"),
                palette::ACCENT,
            );
        } else {
            row_card(
                ui,
                rect,
                "launcher/add",
                &lang::get("horizon.launcher.servers.create"),
                None,
                false,
                servers.can_create && hovered_below(ui, rect, bar_bottom),
            );
        }
        if servers.can_create {
            targets.push((Action::CreateServer, rect));
        }
        y += ROW + GAP + 8.0;
        if servers.lines.is_empty() {
            self.note_lines(ui, &lang::get("horizon.launcher.servers.none"), y);
        }
        let row_h = 72.0;
        for (i, line) in servers.lines.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, row_h);
            let over = hovered_below(ui, rect, bar_bottom);
            card(ui, rect, over);
            let dot = if line.running {
                palette::STATUS_OK
            } else {
                palette::DIM
            };
            ui.rounded(rect.x + 16.0, rect.y + 20.0, 8.0, 8.0, 4.0, dot);
            let button = text_button(ui, rect, &line.toggle);
            let room = button.x - rect.x - 44.0;
            let name = first_line(ui, Face::Medium, 15.0, &line.name, room);
            ui.text(
                Face::Medium,
                15.0,
                rect.x + 32.0,
                rect.y + 14.0,
                palette::TEXT,
                &name,
            );
            let detail = first_line(ui, Face::Regular, 12.0, &line.detail, room);
            ui.text(
                Face::Regular,
                12.0,
                rect.x + 32.0,
                rect.y + 39.0,
                palette::MUTED,
                &detail,
            );
            draw_text_button(
                ui,
                button,
                &line.toggle,
                line.can_toggle,
                !line.running,
                hovered_below(ui, button, bar_bottom),
            );
            if line.can_toggle {
                targets.push((Action::ToggleServer(i), button));
            }
            targets.push((Action::OpenServer(i), rect));
            y += row_h + GAP;
        }
    }

    /// The open server's folder: the folder above, then its folders and files.
    fn draw_files(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        self.text_grid.set(None);
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let Some(files) = &self.view.servers.files else {
            return;
        };
        let path = if files.path.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", files.path)
        };
        ui.text(
            Face::Mono,
            13.0,
            col.x + 2.0,
            y,
            palette::MUTED,
            &first_line(ui, Face::Mono, 13.0, &path, col.w),
        );
        y += 26.0;
        if let Some(error) = &files.error {
            y = self.note_lines(ui, error, y);
        }
        if !files.path.is_empty() {
            let rect = Rect::new(col.x, y, col.w, ROW);
            row_card(
                ui,
                rect,
                "launcher/back",
                "..",
                None,
                false,
                hovered_below(ui, rect, bar_bottom),
            );
            targets.push((Action::FilesUp, rect));
            y += ROW + GAP;
        }
        if files.entries.is_empty() && files.error.is_none() {
            self.note_lines(ui, &lang::get("horizon.launcher.files.empty"), y);
        }
        for (i, entry) in files.entries.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, ROW);
            // Only the rows on screen are drawn: a mods folder may hold hundreds.
            if rect.y + rect.h > bar_bottom && rect.y < ui.h {
                row_card(
                    ui,
                    rect,
                    if entry.dir {
                        "launcher/folder"
                    } else if entry.opens {
                        "launcher/edit"
                    } else {
                        "launcher/info"
                    },
                    &entry.name,
                    Some(&entry.detail),
                    entry.dir,
                    entry.opens && hovered_below(ui, rect, bar_bottom),
                );
            }
            if entry.opens {
                targets.push((Action::FilesEntry(i), rect));
            } else {
                // Unclickable, but the page still scrolls to it.
                targets.push((
                    Action::Open(Page::ServerFiles),
                    Rect::new(rect.x, rect.y, 0.0, rect.h),
                ));
            }
            y += ROW + GAP;
        }
    }

    /// The editor: the file's path and state, Save and Reload, then the lines on screen with their
    /// numbers. The page doesn't scroll: the editor does (`launcher_text`).
    fn draw_file(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        const SIZE: f32 = 13.0;
        const ROW_H: f32 = 19.0;
        self.scroll.set(0.0);
        let col = self.area.get();
        let mut y = self.content_top();
        let Some(file) = self
            .view
            .servers
            .files
            .as_ref()
            .and_then(|f| f.file.as_ref())
        else {
            self.text_grid.set(None);
            return;
        };
        let title = if file.dirty {
            format!("{} •", file.path)
        } else {
            file.path.clone()
        };
        ui.text(
            Face::Mono,
            13.0,
            col.x + 2.0,
            y,
            palette::TEXT,
            &first_line(ui, Face::Mono, 13.0, &title, col.w),
        );
        y += 22.0;
        ui.text(
            Face::Regular,
            12.5,
            col.x + 2.0,
            y,
            if file.status_ok {
                palette::MUTED
            } else {
                palette::DANGER
            },
            &first_line(ui, Face::Regular, 12.5, &file.status, col.w),
        );
        y += 26.0;
        let mut x = col.x;
        for (key, action, primary) in [
            ("horizon.launcher.files.save", Action::FileSave, true),
            ("horizon.launcher.files.reload", Action::FileReload, false),
        ] {
            let label = lang::get(key);
            let w = ui.measure(Face::Medium, 12.5, &label) + 28.0;
            let rect = Rect::new(x, y, w, 36.0);
            let enabled = action != Action::FileSave || file.dirty;
            draw_text_button(
                ui,
                rect,
                &label,
                enabled,
                primary,
                enabled && hovered(ui, rect),
            );
            if enabled {
                targets.push((action, rect));
            }
            x += w + 8.0;
        }
        y += 36.0 + 12.0;
        let bottom = col.y + col.h - 8.0;
        let box_h = (bottom - y).max(ROW_H * 3.0);
        ui.rounded(col.x, y, col.w, box_h, 12.0, palette::SURFACE);
        ui.border(col.x, y, col.w, box_h, 12.0, palette::BORDER);
        let digits = file.line_count.max(1).to_string().len().max(3);
        let char_w = ui.measure(Face::Mono, SIZE, "0000000000") / 10.0;
        let gutter = char_w * digits as f32 + 20.0;
        let grid = TextGrid {
            x: col.x + gutter + 6.0,
            y: y + 10.0,
            char_w: char_w.max(1.0),
            row_h: ROW_H,
            rows: ((box_h - 20.0) / ROW_H).floor().max(1.0) as usize,
            cols: ((col.w - gutter - 18.0) / char_w.max(1.0)).floor().max(4.0) as usize,
        };
        self.text_grid.set(Some(grid));
        for (row, (number, text)) in file.lines.iter().enumerate().take(grid.rows) {
            let ty = grid.y + row as f32 * ROW_H;
            let n = (number + 1).to_string();
            let nx = col.x + gutter - 8.0 - ui.measure(Face::Mono, SIZE, &n);
            ui.text(Face::Mono, SIZE, nx, ty, palette::DIM, &n);
            ui.text(Face::Mono, SIZE, grid.x, ty, palette::TEXT, text);
        }
        if let Some((row, c)) = file.cursor
            && row < grid.rows
        {
            ui.rounded(
                grid.x + c as f32 * grid.char_w - 1.0,
                grid.y + row as f32 * ROW_H - 1.0,
                2.0,
                ROW_H - 2.0,
                1.0,
                palette::ACCENT,
            );
        }
    }

    fn draw_server(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let Some(server) = &self.view.servers.open else {
            return;
        };
        ui.text(
            Face::SemiBold,
            17.0,
            col.x + 2.0,
            y,
            palette::TEXT,
            &first_line(ui, Face::SemiBold, 17.0, &server.name, col.w),
        );
        y += 26.0;
        y = self.note_lines(ui, &server.detail, y);
        for (icon, key, action, enabled) in [
            (
                if server.running {
                    "launcher/close"
                } else {
                    "launcher/play"
                },
                if server.running {
                    "horizon.launcher.server.stop"
                } else {
                    "horizon.launcher.server.start"
                },
                Action::ToggleOpenServer,
                server.can_toggle,
            ),
            (
                "launcher/link",
                "horizon.launcher.server.panel",
                Action::ServerPanel,
                // Always: a server that is off is started by it, one starting waited for, then its panel opens
                // (launcher_servers::panel_login).
                true,
            ),
            (
                "launcher/edit",
                "horizon.launcher.server.files",
                Action::ServerFiles,
                true,
            ),
            (
                "launcher/folder",
                "horizon.launcher.server.folder",
                Action::ServerFolder,
                true,
            ),
        ] {
            let rect = Rect::new(col.x, y, col.w, ROW);
            row_card(
                ui,
                rect,
                icon,
                &lang::get(key),
                None,
                false,
                enabled && hovered_below(ui, rect, bar_bottom),
            );
            if enabled {
                targets.push((action, rect));
            }
            y += ROW + GAP;
        }
        if !server.load.is_empty() {
            y += 12.0;
            ui.text(
                Face::Mono,
                11.5,
                col.x + 2.0,
                y,
                palette::MUTED,
                &lang::get("horizon.launcher.server.load"),
            );
            y += 22.0;
            for line in &server.load {
                ui.text(
                    Face::Mono,
                    13.0,
                    col.x + 2.0,
                    y,
                    palette::TEXT,
                    &first_line(ui, Face::Mono, 13.0, line, col.w),
                );
                y += 20.0;
            }
        }
        if !server.experiments.is_empty() {
            y += 12.0;
            ui.text(
                Face::Mono,
                11.5,
                col.x + 2.0,
                y,
                palette::MUTED,
                &lang::get("horizon.launcher.server.experiments"),
            );
            y += 22.0;
            y = self.note_lines(ui, &lang::get("horizon.launcher.server.exp.note"), y) - 4.0;
            for (i, (label, on)) in server.experiments.iter().enumerate() {
                let rect = Rect::new(col.x, y, col.w, ROW);
                let over = hovered_below(ui, rect, bar_bottom);
                card(ui, rect, over);
                ui.text(
                    Face::Medium,
                    14.5,
                    rect.x + 16.0,
                    rect.y + (ROW - 18.0) / 2.0,
                    palette::TEXT,
                    &first_line(ui, Face::Medium, 14.5, label, rect.w - 90.0),
                );
                switch(ui, rect.x + rect.w - 62.0, rect.y + (ROW - 28.0) / 2.0, *on);
                targets.push((Action::ServerExperiment(i), rect));
                y += ROW + GAP;
            }
        }
        if !server.running {
            return;
        }
        y += 12.0;
        ui.text(
            Face::Mono,
            11.5,
            col.x + 2.0,
            y,
            palette::MUTED,
            &lang::get("horizon.launcher.server.world"),
        );
        y += 22.0;
        let mut x = col.x;
        for op in WorldOp::ALL {
            let label = lang::get(op.label_key());
            let w = ui.measure(Face::Medium, 12.5, &label) + 28.0;
            let rect = Rect::new(x, y, w, 36.0);
            draw_text_button(
                ui,
                rect,
                &label,
                true,
                false,
                hovered_below(ui, rect, bar_bottom),
            );
            targets.push((Action::World(op), rect));
            x += w + 8.0;
        }
        y += 36.0 + 20.0;
        ui.text(
            Face::Mono,
            11.5,
            col.x + 2.0,
            y,
            palette::MUTED,
            &lang::get("horizon.launcher.server.players"),
        );
        y += 22.0;
        if server.players.is_empty() {
            self.note_lines(ui, &lang::get("horizon.launcher.server.nobody"), y);
            return;
        }
        for (i, name) in server.players.iter().enumerate() {
            let labels: Vec<(PlayerOp, String, f32)> = PlayerOp::ALL
                .iter()
                .map(|op| {
                    let label = if *op == PlayerOp::Ban && server.confirm_ban == Some(i) {
                        lang::get("horizon.launcher.server.ban_confirm")
                    } else {
                        lang::get(op.label_key())
                    };
                    let w = ui.measure(Face::Medium, 12.5, &label) + 24.0;
                    (*op, label, w)
                })
                .collect();
            let row: f32 = labels.iter().map(|(_, _, w)| w + 6.0).sum();
            // Too narrow for the name and the buttons on one line: buttons go under the name.
            let wrapped = row + 140.0 > col.w;
            let rect = Rect::new(col.x, y, col.w, if wrapped { 96.0 } else { 56.0 });
            card(ui, rect, false);
            let (mut bx, by) = if wrapped {
                (rect.x + rect.w - 10.0, rect.y + 52.0)
            } else {
                (rect.x + rect.w - 10.0, rect.y + 12.0)
            };
            let mut buttons = Vec::new();
            for (op, label, w) in labels.into_iter().rev() {
                bx -= w;
                buttons.push((op, label, Rect::new(bx, by, w, 32.0)));
                bx -= 6.0;
            }
            if wrapped {
                bx = rect.x + rect.w;
            }
            let room = bx - rect.x - 20.0;
            ui.text(
                Face::Medium,
                14.5,
                rect.x + 16.0,
                rect.y + 17.0,
                palette::TEXT,
                &first_line(ui, Face::Medium, 14.5, name, room),
            );
            for (op, label, button) in buttons {
                let danger = op == PlayerOp::Ban;
                let over = hovered_below(ui, button, bar_bottom);
                if danger && server.confirm_ban == Some(i) {
                    ui.rounded(
                        button.x,
                        button.y,
                        button.w,
                        button.h,
                        10.0,
                        palette::DANGER,
                    );
                    ui.text(
                        Face::Medium,
                        12.5,
                        button.x + 12.0,
                        button.y + 7.0,
                        palette::ON_ACCENT,
                        &label,
                    );
                } else {
                    ui.rounded(
                        button.x,
                        button.y,
                        button.w,
                        button.h,
                        10.0,
                        if over {
                            palette::ACTIVE
                        } else {
                            palette::SURFACE_2
                        },
                    );
                    let ink = if danger {
                        palette::DANGER
                    } else {
                        palette::TEXT
                    };
                    ui.text(
                        Face::Medium,
                        12.5,
                        button.x + 12.0,
                        button.y + 7.0,
                        ink,
                        &label,
                    );
                }
                targets.push((Action::Player(i, op), button));
            }
            y += rect.h + GAP;
        }
    }

    fn draw_pick(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        let row_h = 50.0;
        let n = self.view.choices.len();
        if n > 0 {
            ui.rounded(col.x, y, col.w, row_h * n as f32, 14.0, palette::SURFACE);
            ui.border(col.x, y, col.w, row_h * n as f32, 14.0, palette::BORDER);
        }
        for (i, label) in self.view.choices.iter().enumerate() {
            let rect = Rect::new(col.x, y, col.w, row_h);
            if hovered_below(ui, rect, bar_bottom) {
                ui.rounded(
                    rect.x + 4.0,
                    rect.y + 3.0,
                    rect.w - 8.0,
                    rect.h - 6.0,
                    10.0,
                    palette::HOVER,
                );
            }
            if i > 0 {
                ui.rounded(
                    rect.x + 14.0,
                    rect.y,
                    rect.w - 28.0,
                    1.0,
                    0.0,
                    palette::BORDER,
                );
            }
            ui.text(
                Face::Regular,
                15.0,
                rect.x + 16.0,
                rect.y + 14.0,
                palette::TEXT,
                label,
            );
            if self.view.chosen == Some(i) {
                ui.icon(
                    "launcher/check",
                    rect.x + rect.w - 36.0,
                    rect.y + 15.0,
                    20.0,
                    palette::ACCENT,
                );
            }
            targets.push((Action::Choose(i), rect));
            y += row_h;
        }
    }

    fn draw_edit_profile(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let mut y = self.content_top();
        let bar_bottom = self.bar_bottom();
        ui.text(
            Face::Mono,
            11.5,
            col.x + 2.0,
            y,
            palette::MUTED,
            &lang::get("horizon.launcher.profile.name"),
        );
        y += 22.0;
        let field = Rect::new(col.x, y, col.w, 48.0);
        ui.rounded(field.x, field.y, field.w, field.h, 12.0, palette::SURFACE);
        ui.border(
            field.x,
            field.y,
            field.w,
            field.h,
            12.0,
            if self.view.renaming {
                palette::ACCENT
            } else {
                palette::BORDER
            },
        );
        let shown = if self.view.renaming {
            format!("{}|", self.view.profile_name)
        } else {
            self.view.profile_name.clone()
        };
        ui.text(
            Face::Regular,
            15.0,
            field.x + 14.0,
            field.y + 13.0,
            palette::TEXT,
            &shown,
        );
        if !self.view.renaming {
            ui.icon(
                "launcher/edit",
                field.x + field.w - 34.0,
                field.y + 14.0,
                20.0,
                palette::MUTED,
            );
        }
        targets.push((Action::RenameProfile, field));
        y += 48.0 + 16.0;
        for line in wrap(
            ui,
            Face::Regular,
            13.0,
            &lang::get("horizon.launcher.profile.hint"),
            col.w,
        ) {
            ui.text(Face::Regular, 13.0, col.x + 2.0, y, palette::MUTED, &line);
            y += 19.0;
        }
        y += 16.0;
        if self.view.profile_removable {
            let rect = Rect::new(col.x, y, col.w, ROW);
            if self.view.confirm_remove_profile {
                ui.rounded(rect.x, rect.y, rect.w, rect.h, 12.0, palette::DANGER);
                let label = lang::get("horizon.launcher.profile.remove_confirm");
                let lw = ui.measure(Face::Medium, 15.0, &label);
                ui.text(
                    Face::Medium,
                    15.0,
                    rect.x + (rect.w - lw) / 2.0,
                    rect.y + 16.0,
                    palette::ON_ACCENT,
                    &label,
                );
            } else {
                row_card(
                    ui,
                    rect,
                    "launcher/delete",
                    &lang::get("horizon.launcher.profile.remove"),
                    None,
                    false,
                    hovered_below(ui, rect, bar_bottom),
                );
            }
            targets.push((Action::RemoveProfile, rect));
        }
    }

    fn draw_settings(&self, ui: &mut Ui, targets: &mut Vec<(Action, Rect)>) {
        let col = self.area.get();
        let top = self.content_top() - 6.0;
        let bar_bottom = self.bar_bottom();
        let two_col = wide(ui) && col.w >= TWO_COL_MIN;
        let gap = 18.0;
        let sec_w = if two_col { (col.w - gap) / 2.0 } else { col.w };
        let row_h = 50.0;

        let listed_for = |settings: &[Setting]| -> Vec<(Setting, String)> {
            settings
                .iter()
                .filter_map(|s| {
                    self.view
                        .values
                        .iter()
                        .find(|(v, _)| v == s)
                        .map(|(_, value)| (*s, value.clone()))
                })
                .collect()
        };

        let draw_section = |ui: &mut Ui,
                            targets: &mut Vec<(Action, Rect)>,
                            sx: f32,
                            sy: f32,
                            sw: f32,
                            title: &str,
                            listed: Vec<(Setting, String)>|
         -> f32 {
            if listed.is_empty() {
                return sy;
            }
            ui.text(
                Face::Mono,
                11.0,
                sx + 4.0,
                sy + 6.0,
                palette::MUTED,
                &lang::get(title),
            );
            let mut cy = sy + 26.0;
            let group_h = row_h * listed.len() as f32;
            ui.rounded(sx, cy, sw, group_h, 14.0, palette::SURFACE);
            ui.border(sx, cy, sw, group_h, 14.0, palette::BORDER);
            for (i, (setting, value)) in listed.into_iter().enumerate() {
                let rect = Rect::new(sx, cy, sw, row_h);
                if hovered_below(ui, rect, bar_bottom) {
                    ui.rounded(
                        rect.x + 4.0,
                        rect.y + 3.0,
                        rect.w - 8.0,
                        rect.h - 6.0,
                        10.0,
                        palette::HOVER,
                    );
                }
                if i > 0 {
                    ui.rounded(
                        rect.x + 14.0,
                        rect.y,
                        rect.w - 28.0,
                        1.0,
                        0.0,
                        palette::BORDER,
                    );
                }
                ui.icon(
                    setting.icon(),
                    rect.x + 16.0,
                    rect.y + 15.0,
                    20.0,
                    palette::TEXT,
                );
                let on = self.view.switches.iter().find(|(s, _)| *s == setting);
                let val_reserve = if on.is_some() {
                    72.0
                } else {
                    ui.measure(Face::Mono, 12.0, &value) + 46.0
                };
                let label = first_line(
                    ui,
                    Face::Regular,
                    14.0,
                    &lang::get(setting.label_key()),
                    (rect.w - 48.0 - val_reserve).max(60.0),
                );
                ui.text(
                    Face::Regular,
                    14.0,
                    rect.x + 48.0,
                    rect.y + 14.5,
                    palette::TEXT,
                    &label,
                );
                if let Some((_, on)) = on {
                    switch(ui, rect.x + rect.w - 60.0, rect.y + 11.0, *on);
                } else {
                    let vw = ui.measure(Face::Mono, 12.0, &value);
                    ui.text(
                        Face::Mono,
                        12.0,
                        rect.x + rect.w - 34.0 - vw,
                        rect.y + 16.5,
                        palette::MUTED,
                        &value,
                    );
                    ui.icon(
                        "launcher/next",
                        rect.x + rect.w - 28.0,
                        rect.y + 17.0,
                        16.0,
                        palette::DIM,
                    );
                }
                targets.push((Action::Setting(setting), rect));
                cy += row_h;
            }
            cy + 14.0
        };

        if two_col {
            // Left column: Graphics & Controls; Right column: Accounts & App.
            let mut ly = top;
            for idx in [1usize, 2] {
                let (title, settings) = SECTIONS[idx];
                ly = draw_section(ui, targets, col.x, ly, sec_w, title, listed_for(settings));
            }
            let mut ry = top;
            let rx = col.x + sec_w + gap;
            for idx in [0usize, 3] {
                let (title, settings) = SECTIONS[idx];
                ry = draw_section(ui, targets, rx, ry, sec_w, title, listed_for(settings));
            }
        } else {
            let mut y = top;
            for (title, settings) in SECTIONS {
                y = draw_section(ui, targets, col.x, y, sec_w, title, listed_for(settings));
            }
        }
    }
}

/// A page's top: full-width divider across `pane`, a back button (when `back`) and title aligned
/// with `col`; returns where the page's content starts.
fn top_bar(
    ui: &mut Ui,
    pane: Rect,
    col: Rect,
    title: &str,
    back: bool,
    targets: &mut Vec<(Action, Rect)>,
) -> f32 {
    let tx = if back {
        let rect = Rect::new(col.x, col.y + 9.0, 36.0, 36.0);
        let over = hovered(ui, rect);
        ui.rounded(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            10.0,
            if over {
                palette::SURFACE_2
            } else {
                palette::SURFACE
            },
        );
        ui.border(rect.x, rect.y, rect.w, rect.h, 10.0, palette::BORDER);
        ui.icon(
            "launcher/back",
            rect.x + 8.0,
            rect.y + 8.0,
            20.0,
            palette::TEXT,
        );
        targets.push((Action::Back, rect));
        col.x + 48.0
    } else {
        col.x + 2.0
    };
    let size = if wide(ui) { 20.0 } else { 17.5 };
    let ty = if wide(ui) { col.y + 13.0 } else { col.y + 15.0 };
    ui.text(Face::SemiBold, size, tx, ty, palette::TEXT, title);
    let (line_x, line_w) = if wide(ui) {
        (pane.x, pane.w)
    } else {
        (0.0, ui.w)
    };
    ui.rounded(line_x, col.y + 56.0, line_w, 1.0, 0.0, palette::BORDER);
    col.y + 72.0
}

/// A sign-in page: the boot screen's content in the launcher's look, top to bottom, the buttons
/// after it so the system keyboard never covers them.
fn draw_flow(ui: &mut Ui, pane: Rect, col: Rect, flow: &Flow, targets: &mut Vec<(Action, Rect)>) {
    let c = &flow.content;
    let mut y = top_bar(ui, pane, col, &c.title, flow.back, targets);
    if flow.back
        && let Some(last) = targets.last_mut()
    {
        last.0 = Action::FlowBack;
    }
    let fw = if wide(ui) { col.w.min(620.0) } else { col.w };
    for paragraph in &c.lines {
        for line in wrap(ui, Face::Regular, 15.0, paragraph, fw) {
            ui.text(Face::Regular, 15.0, col.x, y, palette::TEXT, &line);
            y += 22.0;
        }
        y += 10.0;
    }
    if let Some(code) = &c.code {
        ui.text(Face::Mono, 32.0, col.x, y, palette::ACCENT, code);
        y += 56.0;
    }
    if let Some(error) = &c.error {
        for line in wrap(ui, Face::Medium, 14.0, error, fw) {
            ui.text(Face::Medium, 14.0, col.x, y, palette::DANGER, &line);
            y += 20.0;
        }
        y += 10.0;
    }
    for (field, caption, value) in &c.fields {
        ui.text(Face::Mono, 11.5, col.x + 2.0, y, palette::MUTED, caption);
        y += 22.0;
        let rect = Rect::new(col.x, y, fw, 48.0);
        ui.rounded(rect.x, rect.y, rect.w, rect.h, 12.0, palette::SURFACE);
        ui.border(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            12.0,
            if flow.focus == Some(*field) {
                palette::ACCENT
            } else {
                palette::BORDER
            },
        );
        ui.text(
            Face::Regular,
            15.0,
            rect.x + 14.0,
            rect.y + 13.0,
            palette::TEXT,
            value,
        );
        targets.push((Action::Boot(BootAction::FocusField(*field)), rect));
        y += 48.0 + 12.0;
    }
    if let Some(status) = &c.status {
        ui.text(Face::Regular, 13.0, col.x, y, palette::MUTED, status);
        y += 24.0;
    }
    if let Some(progress) = c.progress {
        ui.rounded(col.x, y, fw, 6.0, 3.0, palette::SURFACE_2);
        ui.rounded(
            col.x,
            y,
            fw * progress.clamp(0.0, 1.0),
            6.0,
            3.0,
            palette::ACCENT,
        );
        y += 22.0;
    }
    y += 8.0;
    for (i, (label, action)) in c.buttons.iter().enumerate() {
        let rect = Rect::new(col.x, y, fw, ROW);
        let over = hovered(ui, rect);
        let (fill, ink) = if i == 0 {
            (
                if over {
                    palette::ACCENT_HOVER
                } else {
                    palette::ACCENT
                },
                palette::ON_ACCENT,
            )
        } else {
            (
                if over {
                    palette::SURFACE_2
                } else {
                    palette::SURFACE
                },
                palette::TEXT,
            )
        };
        ui.rounded(rect.x, rect.y, rect.w, rect.h, 12.0, fill);
        if i != 0 {
            ui.border(rect.x, rect.y, rect.w, rect.h, 12.0, palette::BORDER);
        }
        let lw = ui.measure(Face::Medium, 15.0, label);
        ui.text(
            Face::Medium,
            15.0,
            rect.x + (rect.w - lw) / 2.0,
            rect.y + 16.0,
            ink,
            label,
        );
        targets.push((Action::Boot(action.clone()), rect));
        y += ROW + GAP;
    }
}

/// The indigo Play button.
fn play_button(ui: &mut Ui, play: Rect, targets: &mut Vec<(Action, Rect)>) {
    let over = hovered(ui, play);
    ui.rounded(
        play.x,
        play.y,
        play.w,
        play.h,
        12.0,
        if over {
            palette::ACCENT_HOVER
        } else {
            palette::ACCENT
        },
    );
    let label = lang::get("horizon.launcher.play");
    let lw = ui.measure(Face::SemiBold, 16.0, &label);
    let total_w = 18.0 + 10.0 + lw;
    let sx = play.x + (play.w - total_w) / 2.0;
    ui.icon(
        "launcher/play",
        sx,
        play.y + (play.h - 18.0) / 2.0,
        18.0,
        palette::ON_ACCENT,
    );
    ui.text(
        Face::SemiBold,
        16.0,
        sx + 28.0,
        play.y + (play.h - 23.0) / 2.0,
        palette::ON_ACCENT,
        &label,
    );
    targets.push((Action::Play, play));
}

/// The first line of `text` that fits `width`, with an ellipsis when there was more.
fn first_line(ui: &Ui, face: Face, size: f32, text: &str, width: f32) -> String {
    let lines = wrap(ui, face, size, text, width);
    match lines.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, ..] => format!("{first}…"),
    }
}

/// An on/off switch at (`x`, `y`), 46 by 28 dp: indigo with dark knob right when on.
fn switch(ui: &mut Ui, x: f32, y: f32, on: bool) {
    let (track, knob, at) = if on {
        (palette::ACCENT, palette::ON_ACCENT, x + 21.0)
    } else {
        (palette::SURFACE_2, palette::MUTED, x + 3.0)
    };
    ui.rounded(x, y, 46.0, 28.0, 14.0, track);
    if !on {
        ui.border(x, y, 46.0, 28.0, 14.0, palette::BORDER);
    }
    ui.rounded(at, y + 3.0, 22.0, 22.0, 11.0, knob);
}

/// A plate row: an icon, a label, a value or a chevron on the right.
/// A card's plate, lit under the pointer.
fn card(ui: &mut Ui, rect: Rect, over: bool) {
    ui.rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        14.0,
        if over {
            palette::SURFACE_2
        } else {
            palette::SURFACE
        },
    );
    ui.border(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        14.0,
        if over {
            palette::BORDER_STRONG
        } else {
            palette::BORDER
        },
    );
}

/// Where a card's button on the right goes for `label`.
fn text_button(ui: &Ui, card: Rect, label: &str) -> Rect {
    let w = ui.measure(Face::Medium, 12.5, label) + 24.0;
    Rect::new(
        card.x + card.w - w - 14.0,
        card.y + (card.h - 32.0) / 2.0,
        w,
        32.0,
    )
}

/// A small button: filled with the accent when `primary`, greyed when not `enabled`.
fn draw_text_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    enabled: bool,
    primary: bool,
    over: bool,
) {
    let (fill, ink) = match (enabled, primary) {
        (false, _) => (palette::SURFACE_2, palette::DIM),
        (true, true) => (
            if over {
                palette::ACCENT_HOVER
            } else {
                palette::ACCENT
            },
            palette::ON_ACCENT,
        ),
        (true, false) => (
            if over {
                palette::ACTIVE
            } else {
                palette::SURFACE_2
            },
            palette::TEXT,
        ),
    };
    ui.rounded(rect.x, rect.y, rect.w, rect.h, 10.0, fill);
    let lw = ui.measure(Face::Medium, 12.5, label);
    ui.text(
        Face::Medium,
        12.5,
        rect.x + (rect.w - lw) / 2.0,
        rect.y + (rect.h - 18.0) / 2.0,
        ink,
        label,
    );
}

/// A row asking for its second tap, in `fill`.
fn confirm_row(ui: &mut Ui, rect: Rect, label: &str, fill: u32) {
    ui.rounded(rect.x, rect.y, rect.w, rect.h, 12.0, fill);
    let label = first_line(ui, Face::Medium, 14.0, label, rect.w - 24.0);
    let lw = ui.measure(Face::Medium, 14.0, &label);
    ui.text(
        Face::Medium,
        14.0,
        rect.x + (rect.w - lw) / 2.0,
        rect.y + (rect.h - 20.0) / 2.0,
        palette::ON_ACCENT,
        &label,
    );
}

fn row_card(
    ui: &mut Ui,
    rect: Rect,
    icon: &str,
    label: &str,
    value: Option<&str>,
    chevron: bool,
    over: bool,
) {
    ui.rounded(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        12.0,
        if over {
            palette::SURFACE_2
        } else {
            palette::SURFACE
        },
    );
    ui.border(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        12.0,
        if over {
            palette::BORDER_STRONG
        } else {
            palette::BORDER
        },
    );
    ui.icon(
        icon,
        rect.x + 16.0,
        rect.y + (rect.h - 20.0) / 2.0,
        20.0,
        palette::TEXT,
    );
    ui.text(
        Face::Regular,
        14.5,
        rect.x + 48.0,
        rect.y + (rect.h - 21.0) / 2.0,
        palette::TEXT,
        label,
    );
    if let Some(value) = value {
        let vw = ui.measure(Face::Mono, 12.5, value);
        let right_pad = if chevron { 34.0 } else { 16.0 };
        ui.text(
            Face::Mono,
            12.5,
            rect.x + rect.w - right_pad - vw,
            rect.y + (rect.h - 18.0) / 2.0,
            palette::MUTED,
            value,
        );
    }
    if chevron {
        ui.icon(
            "launcher/next",
            rect.x + rect.w - 30.0,
            rect.y + (rect.h - 16.0) / 2.0,
            16.0,
            palette::MUTED,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_upright_gets_about_its_own_density() {
        assert!((LauncherScreen::density_for(1080.0, 2400.0, 2.6) - 2.57).abs() < 0.01);
        assert_eq!(LauncherScreen::density_for(300.0, 600.0, 1.0), 1.0);
        // A PC's window keeps the system's scale.
        assert_eq!(LauncherScreen::density_for(1920.0, 1080.0, 1.5), 1.5);
    }

    /// The frame `draw` makes at `size` pixels, painted as the HUD's shader paints it: RGBA rows.
    fn painted(size: [u32; 2], density: f32, draw: impl Fn(&mut Ui)) -> Vec<u8> {
        use crate::hud::{HudAtlas, HudBatch};
        let atlas = HudAtlas::boot();
        let mut pixels = atlas.pixels().into_owned();
        let mut batch = HudBatch::scratch(size);
        let mut ui = Ui::new(&atlas, &mut batch, (0.0, 0.0));
        ui.set_density(density);
        draw(&mut ui);
        ui.finish();
        for patch in &batch.patches {
            for row in 0..patch.height {
                let from = (row * patch.width * 4) as usize;
                let to = (((patch.y + row) * atlas.width + patch.x) * 4) as usize;
                let n = (patch.width * 4) as usize;
                pixels[to..to + n].copy_from_slice(&patch.rgba[from..from + n]);
            }
        }
        let [w, h] = size;
        let mut out = [0u8, 0, 0, 255].repeat((w * h) as usize);
        // Every quad is two triangles over an upright rectangle.
        for quad in batch.vertices.chunks(6) {
            let edge = |f: fn(f32, f32) -> f32, of: fn(&crate::hud::HudVertex) -> f32, start| {
                quad.iter().map(of).fold(start, f)
            };
            let (inf, ninf) = (f32::INFINITY, f32::NEG_INFINITY);
            let s = batch.scale;
            let (x0, x1) = (
                edge(f32::min, |v| v.pos[0], inf) * s,
                edge(f32::max, |v| v.pos[0], ninf) * s,
            );
            let (y0, y1) = (
                edge(f32::min, |v| v.pos[1], inf) * s,
                edge(f32::max, |v| v.pos[1], ninf) * s,
            );
            let at = |x: bool, y: bool| {
                quad.iter()
                    .find(|v| {
                        (v.pos[0] * s > (x0 + x1) / 2.0) == x
                            && (v.pos[1] * s > (y0 + y1) / 2.0) == y
                    })
                    .map(|v| v.uv)
            };
            let (Some(a), Some(b)) = (at(false, false), at(true, true)) else {
                continue;
            };
            let tint = quad[0].color.to_le_bytes();
            for py in y0.round().max(0.0) as u32..(y1.round().max(0.0) as u32).min(h) {
                for px in x0.round().max(0.0) as u32..(x1.round().max(0.0) as u32).min(w) {
                    let (fx, fy) = (
                        (px as f32 + 0.5 - x0) / (x1 - x0),
                        (py as f32 + 0.5 - y0) / (y1 - y0),
                    );
                    let u = (a[0] + (b[0] - a[0]) * fx) * atlas.width as f32;
                    let v = (a[1] + (b[1] - a[1]) * fy) * atlas.height as f32;
                    let i = ((v as u32).min(atlas.height - 1) * atlas.width
                        + (u as u32).min(atlas.width - 1)) as usize
                        * 4;
                    let alpha = u32::from(pixels[i + 3]) * u32::from(tint[3]) / 255;
                    let o = ((py * w + px) * 4) as usize;
                    for c in 0..3 {
                        let ink = u32::from(pixels[i + c]) * u32::from(tint[c]) / 255;
                        out[o + c] =
                            ((ink * alpha + u32::from(out[o + c]) * (255 - alpha)) / 255) as u8;
                    }
                }
            }
        }
        out
    }

    /// Pictures of the pages, to look at: `MAGNETITE_LAUNCHER_SHOTS=<folder> cargo test -p
    /// horizon-client-lib --lib -- --ignored launcher_pictures`.
    #[test]
    #[ignore = "writes pictures of the pages to look at"]
    fn launcher_pictures() {
        let Some(folder) = std::env::var_os("MAGNETITE_LAUNCHER_SHOTS") else {
            return;
        };
        let folder = std::path::PathBuf::from(folder);
        let _ = std::fs::create_dir_all(&folder);
        crate::lang::set(crate::lang::Language::load(&[], "ru_ru"));
        let setting = |s: Setting, v: &str| (s, v.to_owned());
        let info = |icon, label: &str, value: &str, action| InfoLine {
            icon,
            label: lang::get(label),
            value: value.to_owned(),
            action,
        };
        let link = || Some(Action::Link(String::new()));
        let view = View {
            native: Some(NativeView {
                line: lang::tr("horizon.launcher.native.compiling", &[&412, &880]),
                note: Some(lang::get("horizon.launcher.native.time")),
                button: Some(lang::get("horizon.launcher.native.stop")),
                progress: Some(412.0 / 880.0),
                ..NativeView::default()
            }),
            servers: ServersView {
                available: true,
                lines: vec![
                    ServerLine {
                        name: "Дом с друзьями".into(),
                        detail: "Работает · игроков: 2 из 20 · порт 25565".into(),
                        running: true,
                        toggle: lang::get("horizon.launcher.server.stop"),
                        can_toggle: true,
                    },
                    ServerLine {
                        name: "server-2".into(),
                        detail: "Выключен · порт 25566".into(),
                        running: false,
                        toggle: lang::get("horizon.launcher.server.start"),
                        can_toggle: true,
                    },
                ],
                note: None,
                can_create: true,
                confirm_create: true,
                open: Some(OpenServer {
                    name: "Дом с друзьями".into(),
                    detail: "Работает · игроков: 2 из 20 · порт 25565".into(),
                    running: true,
                    toggle: lang::get("horizon.launcher.server.stop"),
                    can_toggle: true,
                    players: vec!["Kleveroffi".into(), "Lou_0".into()],
                    confirm_ban: Some(1),
                    load: vec![
                        "TPS 20.0 · 95 % тиков быстрее 41 мс · чанков: 1840".into(),
                        "RAM 2.6 GB · CPU 426 %".into(),
                    ],
                    experiments: vec![
                        (lang::get("horizon.launcher.server.exp.gpu"), true),
                        (lang::get("horizon.launcher.server.exp.parallel_tick"), true),
                        (lang::get("horizon.launcher.server.exp.dab"), false),
                    ],
                }),
                files: Some(FilesView {
                    path: "config".into(),
                    entries: vec![
                        FileRow {
                            name: "horizon".into(),
                            dir: true,
                            detail: String::new(),
                            opens: true,
                        },
                        FileRow {
                            name: "anticheat.toml".into(),
                            dir: false,
                            detail: "2 KB".into(),
                            opens: true,
                        },
                        FileRow {
                            name: "icon.png".into(),
                            dir: false,
                            detail: "14 KB · Здесь не редактируется".into(),
                            opens: false,
                        },
                    ],
                    error: None,
                    file: Some(FileEdit {
                        path: "server.toml".into(),
                        lines: [
                            "[world]",
                            "name = \"world\"",
                            "",
                            "[gpu]",
                            "enabled = true",
                            "lead_seconds = 10",
                        ]
                        .iter()
                        .enumerate()
                        .map(|(i, l)| (i, (*l).to_owned()))
                        .collect(),
                        cursor: Some((4, 14)),
                        status: "server.toml is valid".into(),
                        status_ok: true,
                        dirty: true,
                        line_count: 6,
                    }),
                }),
            },
            name: "Kleveroffi".into(),
            account_kind: "Microsoft".into(),
            signed_in: true,
            accounts: vec![
                ("Kleveroffi".into(), "Microsoft".into()),
                ("KleverDev".into(), "Ely.by".into()),
            ],
            current: Some(0),
            profile: "Основной".into(),
            profile_detail: "Minecraft 26.3".into(),
            profiles: vec!["Основной".into(), "Ванилла + Шейдеры".into()],
            server_profiles: vec![
                ServerProfileRow {
                    address: "play.example.org".into(),
                    detail: "Модов: 3".into(),
                    ready: true,
                },
                ServerProfileRow {
                    address: "192.168.1.20:25565".into(),
                    detail: "Файлы модов удалены: зайдите на сервер из обычного профиля".into(),
                    ready: false,
                },
            ],
            profile_current: 0,
            touch_layout: true,
            version: "0.1.0".into(),
            files_ready: true,
            files_line: "Minecraft 26.3 · файлы игры готовы".into(),
            values: vec![
                setting(Setting::Accounts, "2"),
                setting(Setting::GraphicsApi, "Авто"),
                setting(Setting::Resolution, "100 %"),
                setting(Setting::FpsLimit, "Без ограничения"),
                setting(Setting::Memory, "Без ограничения"),
                setting(Setting::Jit, "Выключен"),
                setting(Setting::Sensitivity, "100 %"),
                setting(Setting::Gyro, ""),
                setting(Setting::GyroSensitivity, "100 %"),
                setting(Setting::Vibration, ""),
                setting(Setting::Cutout, ""),
                setting(Setting::Language, "Русский (Россия)"),
                setting(Setting::ServerMods, "Выключены"),
                setting(Setting::Updates, "0.1.0"),
                setting(Setting::Data, "642 МБ"),
                setting(Setting::About, ""),
            ],
            switches: vec![
                (Setting::Gyro, true),
                (Setting::Vibration, true),
                (Setting::Cutout, false),
            ],
            mods: vec![
                ModLine {
                    name: "Farmer's Delight".into(),
                    detail: "1.4.0 · WebAssembly".into(),
                    enabled: true,
                },
                ModLine {
                    name: "Очень длинное название мода, которое не помещается в строку".into(),
                    detail: "0.1 · Lua".into(),
                    enabled: false,
                },
            ],
            mod_page: ModPage {
                name: "Farmer's Delight".into(),
                detail: "1.4.0 · WebAssembly · vectorwing · MIT".into(),
                description:
                    "Расширяет фермерство и кулинарию: новые культуры, кухонная утварь и блюда."
                        .into(),
                enabled: true,
                settings: vec![
                    ModSettingLine {
                        label: "Показывать подсказки в инвентаре и на рабочих столах".into(),
                        value: String::new(),
                        kind: ModSettingKind::Toggle(true),
                    },
                    ModSettingLine {
                        label: "Скорость готовки".into(),
                        value: "1.25".into(),
                        kind: ModSettingKind::Step,
                    },
                    ModSettingLine {
                        label: "Режим".into(),
                        value: "Как в ванильной игре".into(),
                        kind: ModSettingKind::Step,
                    },
                    ModSettingLine {
                        label: "Цвет пара".into(),
                        value: "#3AB3DA".into(),
                        kind: ModSettingKind::Color(0x3AB3DA),
                    },
                ],
                settings_note: String::new(),
                homepage: Some("https://example.com".into()),
                confirm_remove: false,
            },
            ..View::default()
        };
        let data = vec![
            info(
                "launcher/language",
                "horizon.launcher.data.worlds",
                "84 МБ",
                None,
            ),
            info(
                "launcher/mods",
                "horizon.launcher.data.mods",
                "3.2 МБ",
                None,
            ),
            info(
                "launcher/profile",
                "horizon.launcher.data.files",
                "530 МБ",
                None,
            ),
            info(
                "launcher/delete",
                "horizon.launcher.data.cache",
                "12 МБ",
                Some(Action::Clear(Store::Cache)),
            ),
            info(
                "launcher/delete",
                "horizon.launcher.data.downloads",
                "0.0 МБ",
                Some(Action::Clear(Store::Downloads)),
            ),
            info(
                "launcher/refresh",
                "horizon.launcher.data.check",
                "",
                Some(Action::CheckFiles),
            ),
        ];
        let about = vec![
            info(
                "launcher/info",
                "horizon.launcher.updates.current",
                "0.1.0",
                None,
            ),
            info(
                "launcher/github",
                "horizon.launcher.about.project",
                "",
                link(),
            ),
            info("launcher/mods", "horizon.launcher.about.mods", "", link()),
        ];
        let text = |keys: &[&str]| keys.iter().map(|k| lang::get(k)).collect::<Vec<_>>();
        for (name, page, info, info_text) in [
            ("home", Page::Home, Vec::new(), Vec::new()),
            ("settings", Page::Settings, Vec::new(), Vec::new()),
            ("mods", Page::Mods, Vec::new(), Vec::new()),
            ("profiles", Page::Profiles, Vec::new(), Vec::new()),
            (
                "server_profiles",
                Page::ServerProfiles,
                Vec::new(),
                Vec::new(),
            ),
            ("servers", Page::Servers, Vec::new(), Vec::new()),
            ("server", Page::Server, Vec::new(), Vec::new()),
            ("server-files", Page::ServerFiles, Vec::new(), Vec::new()),
            ("server-file", Page::ServerFile, Vec::new(), Vec::new()),
            ("accounts", Page::Accounts, Vec::new(), Vec::new()),
            ("mod", Page::Mod, Vec::new(), Vec::new()),
            (
                "data",
                Page::Data,
                data,
                text(&["horizon.launcher.data.hint"]),
            ),
            (
                "about",
                Page::About,
                about,
                text(&[
                    "horizon.launcher.about.note",
                    "horizon.launcher.about.thanks",
                    "horizon.launcher.about.mojang",
                ]),
            ),
        ] {
            let mut screen = LauncherScreen::new(View {
                info,
                info_text,
                ..view.clone()
            });
            screen.set_page(page);
            if page == Page::Mods {
                screen.set_notice(Some(lang::get("horizon.launcher.import.native")));
            }
            screen.set_insets([0.0, 118.0, 0.0, 68.0]);
            for (kind, size, scale) in [
                ("phone", [786u32, 1704u32], 2.0),
                ("pc", [1300, 875], 1.25),
                ("fullscreen", [1920, 1080], 1.0),
            ] {
                if kind != "phone" {
                    screen.set_insets([0.0; 4]);
                } else if matches!(
                    page,
                    Page::Servers | Page::Server | Page::ServerFiles | Page::ServerFile
                ) {
                    // Servers are a PC page: phones never list them.
                    continue;
                }
                let density = LauncherScreen::density_for(size[0] as f32, size[1] as f32, scale);
                crate::ui_theme::reset_atlas();
                let rgba = painted(size, density, |ui| screen.draw(ui));
                let file =
                    std::fs::File::create(folder.join(format!("{name}-{kind}.png"))).unwrap();
                let mut encoder = png::Encoder::new(file, size[0], size[1]);
                encoder.set_color(png::ColorType::Rgba);
                encoder
                    .write_header()
                    .and_then(|mut w| w.write_image_data(&rgba))
                    .unwrap();
            }
        }
    }

    #[test]
    fn taps_read_the_last_draws_targets() {
        let screen = LauncherScreen::new(View::default());
        *screen.frame.borrow_mut() = Layout {
            density: 2.0,
            targets: vec![(Action::Play, Rect::new(10.0, 100.0, 50.0, 20.0))],
        };
        assert_eq!(screen.click((40.0, 220.0)), Some(Action::Play));
        assert_eq!(screen.click((10.0, 10.0)), None);
    }
}
