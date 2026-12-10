// The Horizon server panel (docs/server.md, section 6). It polls the control API once a second through the
// panel's session; every change carries the X-Horizon header. Text from the server is only ever set with
// textContent, never as HTML.
"use strict";

const $ = (id) => document.getElementById(id);

// --- Talking to the server -------------------------------------------------------------------------------

class SignedOut extends Error {}

async function api(method, path, body) {
  let response;
  try {
    response = await fetch(path, {
      method,
      credentials: "same-origin",
      headers: { "X-Horizon": "1", "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch (e) {
    throw new Error("the server isn't answering");
  }
  if (response.status === 401) throw new SignedOut();
  const value = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(value.error || `error ${response.status}`);
  return value;
}

/// Runs a change and says how it went; returns the reply, or null when it failed.
async function act(method, path, body, done) {
  try {
    const reply = await api(method, path, body);
    const said = reply && Array.isArray(reply.output) ? reply.output.join("\n") : "";
    toast(said || done || "Done.");
    return reply;
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    toast(e.message, true);
    return null;
  }
}

// --- Small helpers -------------------------------------------------------------------------------------

/// An element: h("li", { class: "x", onclick }, child, "text", ...).
function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value == null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key === "class") el.className = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
  for (const child of children.flat()) {
    if (child == null || child === false) continue;
    el.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return el;
}

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

function button(label, action, { kind, iconName, small = true, title } = {}) {
  return h(
    "button",
    { type: "button", class: [kind, small && "small"].filter(Boolean).join(" "), title, "aria-label": title, onclick: action },
    iconName && icon(iconName),
    label && h("span", { class: "label" }, label),
  );
}

function duration(seconds) {
  if (seconds == null) return "";
  const d = Math.floor(seconds / 86400), hr = Math.floor(seconds / 3600) % 24, m = Math.floor(seconds / 60) % 60;
  if (d) return `${d} d ${hr} h`;
  if (hr) return `${hr} h ${m} min`;
  return m ? `${m} min` : `${seconds} s`;
}

function bytes(n) {
  if (n == null) return "–";
  if (n >= 1e9) return `${(n / 1e9).toFixed(2)} GB`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)} MB`;
  return `${Math.max(1, Math.ceil(n / 1e3))} kB`;
}

/// "2026-11-04_18-00-00-name.zip" (backup::file_name) → a date and the name given.
function backupParts(name) {
  const m = /^(\d{4})-(\d{2})-(\d{2})_(\d{2})-(\d{2})-(\d{2})-?(.*?)(\.zip)?$/.exec(name);
  if (!m) return { when: null, label: name.replace(/\.zip$/, "") };
  const when = new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
  return { when, label: m[7] };
}

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
function ago(date) {
  const s = Math.round((Date.now() - date.getTime()) / 1000);
  if (s < 90) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}

/// A steady colour per player name, for the letter avatar (the panel loads no skins from elsewhere).
function avatar(name) {
  let hash = 0;
  for (const c of name) hash = (hash * 31 + c.codePointAt(0)) >>> 0;
  const el = h("span", { class: "avatar", "aria-hidden": "true" }, name.slice(0, 1));
  el.style.background = `hsl(${hash % 360} 55% 42%)`;
  return el;
}

function ping(ms) {
  const quality = ms == null ? "" : ms < 80 ? "good" : ms < 200 ? "fair" : "poor";
  return h("span", { class: "row-side" }, h("span", { class: `ping ${quality}`, "aria-hidden": "true" }, h("i"), h("i"), h("i")), ms == null ? "–" : `${ms} ms`);
}

function fill(listId, emptyId, items) {
  $(listId).replaceChildren(...items);
  if (emptyId) $(emptyId).hidden = items.length > 0;
}

// --- Toasts and the dialog ------------------------------------------------------------------------------

function toast(text, error) {
  const el = h("div", { class: `toast${error ? " error" : ""}` }, text);
  $("toasts").append(el);
  setTimeout(() => el.remove(), error ? 7000 : 4000);
  while ($("toasts").children.length > 3) $("toasts").firstChild.remove();
}

/// Asks before a change: resolves to the fields' values (an object), or null when cancelled.
function ask({ title, text, ok = "OK", danger = false, fields = [] }) {
  const dialog = $("dialog");
  $("dialog-title").textContent = title;
  $("dialog-text").textContent = text || "";
  $("dialog-text").hidden = !text;
  $("dialog-ok").textContent = ok;
  $("dialog-ok").className = danger ? "primary destructive-fill" : "primary";
  const inputs = fields.map((f) => {
    const input = f.options
      ? h("select", { name: f.name }, f.options.map(([value, label]) => h("option", { value }, label)))
      : h("input", { name: f.name, placeholder: f.placeholder || "", maxlength: f.max || 200, autocomplete: "off" });
    return [f.name, input, h("label", {}, f.label, input)];
  });
  $("dialog-fields").replaceChildren(...inputs.map((i) => i[2]));
  dialog.returnValue = "";
  dialog.showModal();
  (inputs[0] ? inputs[0][1] : $("dialog-ok")).focus();
  return new Promise((resolve) => {
    dialog.addEventListener(
      "close",
      () => resolve(dialog.returnValue === "ok" ? Object.fromEntries(inputs.map(([n, i]) => [n, i.value.trim()])) : null),
      { once: true },
    );
  });
}

// --- Pages ----------------------------------------------------------------------------------------------

const PAGES = {
  overview: ["Overview", "How the server is doing right now."],
  players: ["Players", "Who is online, who may join and who is banned."],
  console: ["Console", "The server's log as it happens. Commands run as if typed in the server's console."],
  backups: ["Backups", "Zips of the world and the settings in backups/. Restoring keeps the current world as a backup."],
  reports: ["Crash reports", "The game writes one each time it stops unexpectedly."],
  world: ["World", "The time, the weather and the game rules of the running game."],
  journal: ["Journal", "Every change made through this panel or the API, newest first."],
  settings: ["Settings", "server.toml as a form. Some settings apply at once, the rest after a restart."],
  load: ["Load", "Where the server's time goes: ticks, CPU, memory, worlds and the GPU."],
  files: ["Files", "The server folder. Settings and text files open here; each save keeps the old version."],
  assistant: ["Assistant", "An AI model that runs the server with the panel's own tools. It asks before anything it can't undo."],
};
let page = "overview";

function route() {
  const wanted = location.hash.slice(1);
  page = PAGES[wanted] ? wanted : "overview";
  for (const section of document.querySelectorAll(".page")) section.hidden = section.dataset.page !== page;
  for (const link of document.querySelectorAll(".nav a")) {
    if (link.dataset.page === page) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  $("page-title").textContent = PAGES[page][0];
  $("page-lead").textContent = PAGES[page][1];
  document.title = `${PAGES[page][0]} · ${state.config ? state.config.server.motd : "Magnetite server"}`;
  if (page === "console") scrollLog(true);
  if (page === "journal") refreshJournal();
  if (page === "files" && !files.loaded) openFolder("");
  if (page === "load") refreshMinutes().then(renderLoad);
  if (page === "assistant") aboutAssistant();
  if (page === "settings" && !Object.keys(settings.changes).length && !(settings.mode === "file" && $("settings-file-text").value !== settings.file.saved)) renderSettings();
  if (state.status) renderUpdate(state.status.update);
  renderCharts();
}

function show(view) {
  $("app").hidden = view !== "app";
  $("signed-out").hidden = view !== "signed-out";
  $("gone").hidden = view !== "gone";
}

// --- State ----------------------------------------------------------------------------------------------

const state = {
  status: null,
  samples: [],
  metricsSince: 0,
  logNext: 0,
  lines: [],
  players: null,
  journal: [],
  backups: [],
  crashes: [],
  config: null,
};

// --- Status, power and update ---------------------------------------------------------------------------

function renderStatus(status) {
  state.status = status;
  const phase = $("phase");
  phase.textContent = status.phase;
  phase.className = `state ${status.phase}`;
  $("uptime").textContent = status.engine_uptime_seconds != null ? `· up ${duration(status.engine_uptime_seconds)}` : "";
  $("version").textContent = `horizon-server ${status.version}`;
  const stopped = status.phase === "stopped";
  $("start").hidden = !stopped;
  $("restart").hidden = stopped;
  const crashes = state.crashes.length;
  $("nav-reports").textContent = crashes ? String(crashes) : "";
  renderUpdate(status.update);
  renderOnline();
  renderFacts();
}

// Updates (horizon-server update): a newer release, one under way, or how the last one ended.
function renderUpdate(update) {
  const offer = update && !update.busy && update.available;
  let text = "";
  if (update && update.busy) text = `Updating: ${update.busy}…`;
  else if (offer) text = `Magnetite ${update.available} is out. This server runs ${update.installed}.`;
  else if (update && update.last && !update.ok) text = update.last;
  $("update").hidden = !text || page !== "overview";
  $("update").classList.toggle("failed", Boolean(update && update.last && !update.ok && !update.busy && !offer));
  $("update-text").textContent = text;
  $("update-button").hidden = !offer;
}

function onlinePlayers() {
  const game = state.status && state.status.sample && state.status.sample.game;
  return (game && game.players) || [];
}

function maxPlayers() {
  const game = state.status && state.status.sample && state.status.sample.game;
  return (game && game.max_players) || (state.config && state.config.server.max_players) || null;
}

// --- Charts ---------------------------------------------------------------------------------------------

function sparkline(id, values, opts = {}) {
  const { max, line } = opts;
  const canvas = $(id);
  if (!canvas || !canvas.offsetParent) return;
  const ratio = window.devicePixelRatio || 1;
  const width = canvas.clientWidth, height = canvas.clientHeight;
  if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
  }
  const g = canvas.getContext("2d");
  g.setTransform(ratio, 0, 0, ratio, 0, 0);
  g.clearRect(0, 0, width, height);
  const css = getComputedStyle(document.documentElement);
  const accent = css.getPropertyValue("--accent-soft").trim();
  const known = values.filter((v) => v != null);
  const top = Math.max(max || 0, ...known, 1e-9) * 1.08;
  const y = (v) => height - 2 - (v / top) * (height - 4);
  if (line != null) {
    g.strokeStyle = css.getPropertyValue("--rule").trim();
    g.lineWidth = 1;
    g.setLineDash([3, 4]);
    g.beginPath();
    g.moveTo(0, y(line));
    g.lineTo(width, y(line));
    g.stroke();
    g.setLineDash([]);
  }
  const span = opts.span || 600;
  const x = (i) => width - ((values.length - 1 - i) / (span - 1)) * width;
  // Runs of known values, each drawn as a line over a soft fill.
  const runs = [];
  values.forEach((v, i) => {
    if (v == null) return;
    if (!runs.length || values[i - 1] == null) runs.push([]);
    runs[runs.length - 1].push([x(i), y(v)]);
  });
  const gradient = g.createLinearGradient(0, 0, 0, height);
  gradient.addColorStop(0, `color-mix(in srgb, ${accent} 30%, transparent)`);
  gradient.addColorStop(1, "transparent");
  for (const run of runs) {
    g.beginPath();
    run.forEach(([px, py], i) => (i ? g.lineTo(px, py) : g.moveTo(px, py)));
    g.strokeStyle = accent;
    g.lineWidth = 1.6;
    g.lineJoin = "round";
    g.stroke();
    g.lineTo(run[run.length - 1][0], height);
    g.lineTo(run[0][0], height);
    g.closePath();
    g.fillStyle = gradient;
    g.fill();
  }
}

function renderCharts() {
  if (page !== "overview") return;
  const s = state.samples;
  const last = s[s.length - 1] || {};
  const tps = last.tps, mspt = last.mspt;
  $("tps-now").textContent = tps == null ? "–" : tps.toFixed(1);
  $("tps-now").className = tps == null ? "none" : tps < 15 ? "bad" : tps < 19.5 ? "meh" : "";
  $("mspt-now").textContent = mspt == null ? "–" : `${mspt.toFixed(1)} ms`;
  $("mspt-now").className = mspt == null ? "none" : mspt > 50 ? "bad" : mspt > 40 ? "meh" : "";
  $("mspt-note").textContent = last.mspt_p95 != null ? `95 % of ticks under ${last.mspt_p95.toFixed(1)} ms · budget 50 ms` : "budget 50 ms";
  const online = onlinePlayers().length, cap = maxPlayers();
  $("players-now").textContent = state.status && state.status.sample && state.status.sample.game ? `${online}${cap ? ` / ${cap}` : ""}` : "–";
  const peak = Math.max(0, ...s.map((x) => x.players || 0));
  $("players-note").textContent = s.length ? `peak ${peak} in the last ${Math.max(1, Math.round(s.length / 60))} min` : "";
  $("ram-now").textContent = bytes(last.rss_bytes);
  $("cpu-note").textContent = last.cpu_percent == null ? "" : `CPU ${Math.round(last.cpu_percent)} % of a core`;
  sparkline("tps", s.map((x) => x.tps), { max: 20, line: 20 });
  sparkline("mspt", s.map((x) => x.mspt), { max: 50, line: 50 });
  sparkline("players-chart", s.map((x) => x.players), { max: cap || 1 });
  sparkline("ram", s.map((x) => (x.rss_bytes == null ? null : x.rss_bytes / 1e9)));
}

// --- Overview -------------------------------------------------------------------------------------------

function renderOnline() {
  const players = onlinePlayers();
  $("nav-players").textContent = state.status && state.status.sample && state.status.sample.game ? String(players.length) : "";
  fill("overview-players", "overview-no-players", players.slice(0, 6).map((p) => h("li", {}, avatar(p.name), h("span", { class: "row-main" }, h("b", {}, p.name), isOp(p.name) && h("small", {}, "Operator")), ping(p.ping_ms))));
  if (page === "players") renderPlayers();
}

function renderFacts() {
  const c = state.config, s = state.status;
  if (!c || !s) return;
  $("server-name").textContent = c.server.motd || "Magnetite server";
  $("server-address").textContent = c.server.bind ? `${c.server.bind}:${c.server.port}` : `port ${c.server.port}`;
  const last = state.backups.map((b) => backupParts(b.name).when).filter(Boolean).sort((a, b) => b - a)[0];
  const facts = [
    ["Game", `${cap(c.world.game_mode)}, ${c.world.difficulty}${c.world.hardcore ? ", hardcore" : ""}`],
    ["World", c.world.name],
    ["Who can join", c.server.whitelist ? "Whitelisted players" : "Everyone"],
    ["Accounts", c.server.online_mode ? "Checked with Minecraft" : "Not checked (offline mode)"],
    ["Last backup", last ? `${ago(last)} · every ${c.backups.every}` : `none yet · every ${c.backups.every}`],
    ["Supervisor up", duration(s.uptime_seconds)],
  ];
  if (s.crashes) facts.push(["Crashes", `${s.crashes} since the supervisor started`]);
  $("facts").replaceChildren(...facts.flatMap(([k, v]) => [h("dt", {}, k), h("dd", {}, v)]));
}

const cap = (text) => (text ? text[0].toUpperCase() + text.slice(1) : "");

// --- Players --------------------------------------------------------------------------------------------

function isOp(name) {
  return Boolean(state.players && state.players.ops.some((o) => o.name.toLowerCase() === name.toLowerCase()));
}

async function kick(name) {
  const answer = await ask({ title: `Kick ${name}?`, text: "They can join again straight away.", ok: "Kick", danger: true, fields: [{ name: "reason", label: "Reason (optional)", placeholder: "Shown to the player" }] });
  if (answer) await act("POST", "/api/v1/players/kick", { name, reason: answer.reason || undefined }, `Kicked ${name}.`);
}

async function ban(name) {
  const answer = await ask({ title: `Ban ${name}?`, text: "They are kicked and can't join until you pardon them.", ok: "Ban", danger: true, fields: [{ name: "reason", label: "Reason (optional)", placeholder: "Shown to the player" }] });
  if (answer && (await act("POST", "/api/v1/players/ban", { name, reason: answer.reason || undefined }, `Banned ${name}.`))) refreshLists();
}

async function toggleOp(name) {
  const op = isOp(name);
  if (await act("POST", op ? "/api/v1/players/deop" : "/api/v1/players/op", { name }, op ? `${name} is no longer an operator.` : `${name} is now an operator.`)) refreshLists();
}

/// The actions behind a player's "More" button: each asks for what it needs, then runs.
const PLAYER_ACTIONS = {
  gamemode: ["Game mode", async (name) => {
    const a = await ask({ title: `Game mode for ${name}`, ok: "Set", fields: [{ name: "mode", label: "Mode", options: [["survival", "Survival"], ["creative", "Creative"], ["adventure", "Adventure"], ["spectator", "Spectator"]] }] });
    if (a) await act("POST", "/api/v1/players/gamemode", { name, mode: a.mode });
  }],
  teleport: ["Teleport", async (name) => {
    const others = onlinePlayers().map((p) => p.name).filter((n) => n !== name);
    const a = await ask({
      title: `Teleport ${name}`,
      text: "To another player, or leave that empty and give a place.",
      ok: "Teleport",
      fields: [
        { name: "to", label: "To player", options: [["", "A place instead"], ...others.map((n) => [n, n])] },
        { name: "x", label: "X", placeholder: "0" },
        { name: "y", label: "Y", placeholder: "64" },
        { name: "z", label: "Z", placeholder: "0" },
        { name: "dimension", label: "Dimension", options: [["", "Where they are"], ["minecraft:overworld", "Overworld"], ["minecraft:the_nether", "Nether"], ["minecraft:the_end", "The End"]] },
      ],
    });
    if (!a) return;
    if (a.to) return act("POST", "/api/v1/players/teleport", { name, to: a.to });
    const [x, y, z] = [a.x, a.y, a.z].map(Number);
    if ([a.x, a.y, a.z].some((v) => v === "") || [x, y, z].some((v) => !Number.isFinite(v))) return toast("Give X, Y and Z as numbers.", true);
    await act("POST", "/api/v1/players/teleport", { name, x, y, z, dimension: a.dimension || undefined });
  }],
  effect: ["Give an effect", async (name) => {
    const a = await ask({ title: `Effect for ${name}`, ok: "Give", fields: [
      { name: "effect", label: "Effect", placeholder: "speed, regeneration, night_vision…" },
      { name: "seconds", label: "Seconds (or infinite)", placeholder: "60" },
      { name: "amplifier", label: "Level − 1 (0 to 255)", placeholder: "0" },
    ] });
    if (!a) return;
    const seconds = a.seconds === "infinite" ? "infinite" : Number(a.seconds || 60);
    await act("POST", "/api/v1/players/effect", { name, effect: a.effect, seconds, amplifier: Number(a.amplifier || 0) });
  }],
  clear: ["Clear effects", (name) => act("POST", "/api/v1/players/clear-effects", { name })],
  mute: ["Mute", async (name) => {
    const a = await ask({ title: `Mute ${name}?`, text: "They can't chat or message until the mute ends. Only on servers that filter chat.", ok: "Mute", fields: [
      { name: "duration", label: "For how long", options: [["", "Until unmuted"], ["10m", "10 minutes"], ["1h", "1 hour"], ["1d", "1 day"], ["7d", "7 days"]] },
      { name: "reason", label: "Reason (optional)" },
    ] });
    if (a) await act("POST", "/api/v1/players/mute", { name, duration: a.duration || undefined, reason: a.reason || undefined });
  }],
  unmute: ["Unmute", (name) => act("POST", "/api/v1/players/unmute", { name })],
  kill: ["Kill", async (name) => {
    if (await ask({ title: `Kill ${name}?`, text: "They drop their items unless keep_inventory is on.", ok: "Kill", danger: true })) {
      await act("POST", "/api/v1/players/kill", { name });
    }
  }],
};

async function more(name) {
  const a = await ask({ title: name, ok: "Next", fields: [{ name: "action", label: "Action", options: Object.entries(PLAYER_ACTIONS).map(([k, [label]]) => [k, label]) }] });
  if (a && PLAYER_ACTIONS[a.action]) await PLAYER_ACTIONS[a.action][1](name);
}

function renderPlayers() {
  const lists = state.players;
  const online = onlinePlayers();
  fill("players-online", "players-none", online.map((p) => h(
    "li", {},
    avatar(p.name),
    h("span", { class: "row-main" }, h("b", {}, p.name), h("small", {}, isOp(p.name) ? "Operator" : "Player")),
    ping(p.ping_ms),
    h("span", { class: "row-actions" },
      button("Heal", () => act("POST", "/api/v1/players/heal", { name: p.name }, `Healed ${p.name}.`), { kind: "ghost" }),
      button("Feed", () => act("POST", "/api/v1/players/feed", { name: p.name }, `Fed ${p.name}.`), { kind: "ghost" }),
      button("More", () => more(p.name), { kind: "ghost" }),
      button(isOp(p.name) ? "Deop" : "Op", () => toggleOp(p.name), { kind: "ghost" }),
      button("Kick", () => kick(p.name), { kind: "ghost" }),
      button("Ban", () => ban(p.name), { kind: "destructive" })),
  )));
  if (!lists) return;
  const banRow = (title, detail, tag, pardon) => h(
    "li", {}, h("span", { class: "file-icon" }, icon("user")),
    h("span", { class: "row-main" }, h("b", {}, title), h("small", {}, detail)),
    h("span", { class: "tag danger" }, tag),
    h("span", { class: "row-actions" }, button("Pardon", pardon, { kind: "ghost" })),
  );
  const since = (b) => [b.reason || "No reason given", b.created ? `since ${b.created.slice(0, 10)}` : null, b.expires ? `until ${b.expires.slice(0, 10)}` : null].filter(Boolean).join(" · ");
  fill("bans", "bans-none", [
    ...lists.bans.map((b) => banRow(b.name, since(b), b.expires ? "For a while" : "For good", async () => {
      if (await act("POST", "/api/v1/players/pardon", { name: b.name }, `Pardoned ${b.name}.`)) refreshLists();
    })),
  ]);
  fill("ip-bans", "ip-bans-none", (lists.ip_bans || []).map((b) => banRow(b.ip, since(b), "Address", async () => {
    if (await act("POST", "/api/v1/players/pardon-ip", { ip: b.ip }, `Pardoned ${b.ip}.`)) refreshLists();
  })));
}

// --- Console --------------------------------------------------------------------------------------------

const MAX_LINES = 2000;

function kind(line) {
  if (line.startsWith("> ")) return "you";
  if (/\/(ERROR|FATAL)\]/.test(line)) return "error";
  if (/\/WARN\]/.test(line)) return "warn";
  if (/\]: (<[^>]+>|\[[^\]]+\] )/.test(line) && !/\[Supervisor\//.test(line)) return "chat";
  if (/\[Supervisor\//.test(line)) return "sup";
  return "";
}

function lineElement(line) {
  const k = kind(line);
  const m = /^(\[\d\d:\d\d:\d\d\])(.*)$/.exec(line);
  return h("span", { class: `line ${k}` }, m ? [h("span", { class: "t" }, m[1]), m[2]] : line);
}

function atBottom(el) {
  return el.scrollTop + el.clientHeight >= el.scrollHeight - 12;
}

function scrollLog(force) {
  const log = $("log");
  if (force) log.scrollTop = log.scrollHeight;
  $("jump").hidden = atBottom(log);
}

function appendLog(lines) {
  if (!lines.length) return;
  state.lines.push(...lines);
  const trimmed = state.lines.length > MAX_LINES + 100;
  if (trimmed) state.lines.splice(0, state.lines.length - MAX_LINES);
  const log = $("log");
  const stick = atBottom(log);
  if (trimmed) renderLog();
  else log.append(...lines.map(lineElement));
  if (stick) log.scrollTop = log.scrollHeight;
  else $("jump").hidden = false;
  $("log-tail").replaceChildren(...state.lines.slice(-10).map(lineElement));
  $("log-tail").scrollTop = $("log-tail").scrollHeight;
}

function renderLog() {
  $("log").replaceChildren(...state.lines.map(lineElement));
  scrollLog(true);
}

const history = [];
let historyAt = 0;

// --- Backups --------------------------------------------------------------------------------------------

function renderBackups() {
  const list = [...state.backups].sort((a, b) => (backupParts(b.name).when || 0) - (backupParts(a.name).when || 0));
  const c = state.config;
  $("backup-schedule").textContent = c ? (c.backups.every === "0" ? "Automatic backups are off." : `Automatic backup every ${c.backups.every}, the last ${c.backups.keep} kept.`) : "";
  fill("backups", "no-backups", list.map((b) => {
    const { when, label } = backupParts(b.name);
    const title = label || (when ? dateFormat.format(when) : b.name);
    const detail = [when && label ? dateFormat.format(when) : null, when ? ago(when) : null].filter(Boolean).join(" · ");
    return h(
      "li", {}, h("span", { class: "file-icon" }, icon("folder-01")),
      h("span", { class: "row-main" }, h("b", {}, title), h("small", {}, detail || b.name)),
      h("span", { class: "row-side" }, bytes(b.bytes)),
      h("span", { class: "row-actions" },
        button("Restore", () => restore(b.name), { kind: "ghost" })),
    );
  }));
}

async function restore(name) {
  const answer = await ask({
    title: "Restore this backup?",
    text: "The server restarts with it; players are disconnected for a moment. The current world is kept in backups/.",
    ok: "Restore",
    danger: true,
  });
  if (answer) await act("POST", "/api/v1/restore", { name }, `Restoring ${name}: the server is restarting.`);
}

// --- Crash reports ------- -----------------------------------------------------------------------------

let crashShown = null;

/// "crash-2026-11-03_21.14.07-server.txt" → "Nov 3, 2026, 9:14 PM".
function crashTitle(name) {
  const m = /^crash-(\d{4})-(\d{2})-(\d{2})_(\d{2})\.(\d{2})\.(\d{2})/.exec(name);
  return m ? dateFormat.format(new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6])) : name;
}

function renderCrashes() {
  $("nav-reports").textContent = state.crashes.length ? String(state.crashes.length) : "";
  fill("crashes", "no-crashes", state.crashes.map((r) => {
    const li = h(
      "li", { class: r.name === crashShown ? "selected" : "" }, h("span", { class: "file-icon" }, icon("information-circle")),
      h("span", { class: "row-main" }, h("b", {}, crashTitle(r.name)), h("small", {}, `${r.name} · ${bytes(r.bytes)}`)),
      h("span", { class: "row-actions" }, button("Read", () => readCrash(r.name), { kind: "ghost" })),
    );
    return li;
  }));
}

async function readCrash(name) {
  try {
    const response = await fetch(`/api/v1/crash-reports/read?name=${encodeURIComponent(name)}`, { credentials: "same-origin", headers: { "X-Horizon": "1" } });
    if (!response.ok) throw new Error((await response.json().catch(() => ({}))).error || `error ${response.status}`);
    crashShown = name;
    $("crash-name").textContent = name;
    $("crash-text").textContent = await response.text();
    $("crash-viewer").hidden = false;
    renderCrashes();
  } catch (e) {
    toast(e.message, true);
  }
}

// --- Load -----------------------------------------------------------------------------------------------

const load = { window: 600, minutes: [], minutesSince: 0, fetched: 0 };

async function refreshMinutes() {
  // The minutes change once a minute: fetch what's new at most every 20 s.
  if (Date.now() - load.fetched < 20000) return;
  load.fetched = Date.now();
  try {
    const reply = await api("GET", `/api/v1/metrics/history?since=${load.minutesSince}`);
    for (const m of reply.minutes) {
      load.minutes.push(m);
      load.minutesSince = m.t;
    }
    load.minutes.splice(0, Math.max(0, load.minutes.length - 1440));
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
  }
}

function percentile(values, q) {
  const v = values.filter((x) => x != null).sort((a, b) => a - b);
  return v.length ? v[Math.min(v.length - 1, Math.floor(v.length * q))] : null;
}

function ms(v) {
  return v == null ? "–" : `${v.toFixed(1)} ms`;
}

function renderLoad() {
  if (page !== "load") return;
  for (const b of document.querySelectorAll("#load-window button")) {
    b.setAttribute("aria-pressed", String(+b.dataset.seconds === load.window));
  }
  // 10 minutes from the samples (one a second); an hour or a day from the minutes.
  const rows = load.window === 600 ? state.samples : load.minutes.slice(-(load.window / 60));
  const span = load.window === 600 ? 600 : load.window / 60;
  const p95 = rows.map((x) => x.mspt_p95);
  const slow = load.window === 600
    ? state.samples.filter((x) => x.mspt_p95 != null && x.mspt_p95 > 50).length
    : rows.reduce((n, x) => n + (x.slow_seconds || 0), 0);
  $("load-percentiles").textContent =
    `average ${ms(percentile(rows.map((x) => x.mspt), 0.5))} · p95 ${ms(percentile(p95, 0.5))} · worst p95 ${ms(percentile(p95, 1))}`;
  $("load-slow").textContent = String(slow);
  $("load-slow-note").textContent = load.window === 600 ? "seconds over 50 ms, last 10 min" : `seconds over 50 ms, last ${load.window === 3600 ? "hour" : "24 hours"}`;
  sparkline("load-mspt", p95, { max: 50, line: 50, span });
  sparkline("load-cpu", rows.map((x) => x.cpu_percent), { span });
  const last = state.samples[state.samples.length - 1] || {};
  $("load-cpu-now").textContent = last.cpu_percent == null ? "–" : `${Math.round(last.cpu_percent)} %`;
  $("load-ram-now").textContent = bytes(last.rss_bytes);
  const game = state.status && state.status.sample && state.status.sample.game;
  $("load-chunks-now").textContent = game && game.chunks != null ? String(game.chunks) : "–";
  const levels = (game && game.levels) || [];
  fill("load-levels", "load-no-levels", levels.map((l) => h(
    "li", {}, h("span", { class: "row-main" }, h("b", {}, l.dimension), h("small", {}, `${l.chunks} chunks · ${l.entities} entities`)),
  )));
  const gpu = game && game.gpu;
  $("load-gpu").hidden = !gpu;
  if (gpu) {
    const share = gpu.taken + gpu.generated_without ? Math.round((100 * gpu.taken) / (gpu.taken + gpu.generated_without)) : 0;
    const facts = [
      ["Backend", gpu.backend.toUpperCase()],
      ["Chunks from the GPU", `${share} % (${gpu.taken} of ${gpu.taken + gpu.generated_without})`],
      ["Answers waiting in RAM", `${gpu.ready_mb} MB${gpu.budget_mb ? ` of ${gpu.budget_mb} MB` : ""}`],
      ["Queued", String(gpu.queued)],
      ["Lead", `${gpu.lead_seconds} s`],
      ["Batch", gpu.batches ? `${gpu.batch_ms.toFixed(1)} ms · ${gpu.batches} batches` : "none yet"],
    ];
    $("load-gpu-facts").replaceChildren(...facts.flatMap(([k, v]) => [h("dt", {}, k), h("dd", {}, v)]));
  }
}

// --- Settings -------------------------------------------------------------------------------------------

/// Sections the panel can't change: none. The panel is the server's owner (signed in with a link from the
/// server folder), and the server lets its owner change every setting (settings::changeable_by_owner).
const LOCKED = [];
/// Settings that change how the game behaves: shown apart, off by default.
const EXPERIMENTS = ["gpu.", "engine.parallel_tick", "entities.dab"];
const settings = {
  changes: {},
  /// plain: names, explanations and tips; raw: keys and values; file: server.toml in an editor.
  mode: ["plain", "raw", "file"].includes(localStorage.getItem("settingsMode")) ? localStorage.getItem("settingsMode") : "plain",
  /// The plain view's language: the browser's (Russian or Ukrainian: Russian), or the one picked.
  lang: localStorage.getItem("settingsLang") || (/^(ru|uk)/.test(navigator.language || "") ? "ru" : "en"),
  file: { saved: "", modified: 0 },
};
const HELP = typeof SETTINGS_HELP === "object" ? SETTINGS_HELP : { sections: {}, keys: {} };

/// Words of the plain view in its language.
const SETTINGS_WORDS = {
  en: { aiKey: "API key", aiKeyAbout: "The assistant's key. Kept in .horizon/ai-key on the server, never shown back.", aiKeySet: "set", aiKeyNone: "not set", aiKeySave: "Save key", aiKeyClear: "Remove", aiKeyPlaceholder: "paste the key", aiKeySaved: "Key saved.", aiKeyCleared: "Key removed.", changed: "changed", locked: "change it in server.toml on the server", asText: "edit in the File view", experiments: "Experiments", expNote: "change how the game behaves · off by default" },
  ru: { aiKey: "Ключ API", aiKeyAbout: "Ключ ассистента. Хранится в .horizon/ai-key на сервере и обратно не показывается.", aiKeySet: "задан", aiKeyNone: "не задан", aiKeySave: "Сохранить ключ", aiKeyClear: "Удалить", aiKeyPlaceholder: "вставьте ключ", aiKeySaved: "Ключ сохранён.", aiKeyCleared: "Ключ удалён.", changed: "изменено", locked: "меняется только в server.toml на сервере", asText: "правится в режиме «Файл»", experiments: "Эксперименты", expNote: "меняют поведение игры · выключены по умолчанию" },
};
const words = () => SETTINGS_WORDS[settings.lang] || SETTINGS_WORDS.en;

/// A setting's plain name, explanation and tip; a setting the help doesn't know: its key in words.
function helpFor(key) {
  const entry = HELP.keys[key];
  const text = entry && (entry[settings.lang] || entry.en);
  if (text) return { name: text[0], about: text[1], tip: text[2], choices: entry.choices };
  const name = key.split(".").pop().replace(/[_-]+/g, " ");
  return { name: cap(name), about: "", tip: "", choices: entry && entry.choices };
}

function sectionName(section) {
  const entry = HELP.sections[section];
  return (entry && (entry[settings.lang] || entry.en)) || cap(section.replace(/_/g, " "));
}

function settingsCount() {
  const n = Object.keys(settings.changes).length;
  $("settings-save").disabled = !n;
  $("settings-count").textContent = n ? `${n} ${settings.mode === "plain" ? words().changed : "changed"}` : "";
}

function isExperiment(key) {
  return EXPERIMENTS.some((e) => (e.endsWith(".") ? key.startsWith(e) : key.startsWith(e)));
}

function settingInput(key, value, locked, choices) {
  const onChange = (v) => {
    if (v === value) delete settings.changes[key];
    else settings.changes[key] = v;
    settingsCount();
  };
  if (choices && typeof value === "string") {
    const select = h("select", { class: "field", "aria-label": key, disabled: locked });
    const names = Object.entries(choices);
    if (!choices[value]) names.unshift([value, { en: value, ru: value }]);
    for (const [v, label] of names) {
      const option = h("option", { value: v }, label[settings.lang] || label.en || v);
      option.selected = v === value;
      select.append(option);
    }
    select.addEventListener("change", () => onChange(select.value));
    return select;
  }
  if (typeof value === "boolean") {
    const input = h("input", { type: "checkbox", role: "switch", class: "switch", "aria-label": key, disabled: locked });
    input.checked = value;
    input.addEventListener("change", () => onChange(input.checked));
    return input;
  }
  if (typeof value === "number") {
    const input = h("input", { type: "number", class: "field mono", "aria-label": key, disabled: locked, step: Number.isInteger(value) ? "1" : "any" });
    input.value = String(value);
    input.addEventListener("input", () => input.value !== "" && onChange(Number(input.value)));
    return input;
  }
  if (typeof value === "string") {
    const input = h("input", { type: "text", class: "field", "aria-label": key, disabled: locked });
    input.value = value;
    input.addEventListener("input", () => onChange(input.value));
    return input;
  }
  return h("span", { class: "faint" }, settings.mode === "plain" ? words().asText : "edit server.toml as text");
}

function renderSettings() {
  for (const b of $("settings-mode").querySelectorAll("button")) b.setAttribute("aria-pressed", String(b.dataset.mode === settings.mode));
  $("settings-lang").textContent = settings.lang.toUpperCase();
  $("settings-lang").hidden = settings.mode !== "plain";
  $("settings-cards").hidden = settings.mode === "file";
  $("settings-file").hidden = settings.mode !== "file";
  settings.changes = {};
  settingsCount();
  if (settings.mode === "file") return loadSettingsFile();
  if (settings.mode === "plain") return renderPlainSettings();
  renderRawSettings();
}

/// Every setting the file has, and those the help knows a default for that it doesn't (a section isn't
/// written while all of it is default): section, key, value.
function settingRows() {
  const config = state.config || {};
  const rows = [];
  const seen = new Set();
  for (const [section, values] of Object.entries(config)) {
    if (!values || typeof values !== "object" || Array.isArray(values)) continue;
    for (const [name, value] of Object.entries(values)) {
      if (value && typeof value === "object") continue;
      const key = `${section}.${name}`;
      seen.add(key);
      rows.push([section, key, value]);
    }
  }
  for (const [key, entry] of Object.entries(HELP.keys)) {
    if (seen.has(key) || entry.def === undefined) continue;
    rows.push([key.split(".")[0], key, entry.def]);
  }
  return rows;
}

/// The assistant's key: a field to paste it in (sent once, kept on the server, never read back) and whether one is set.
function aiKeyRow() {
  const w = words();
  const status = h("small", { class: "faint" }, "…");
  api("GET", "/api/v1/ai").then((a) => { status.textContent = a.key ? w.aiKeySet : w.aiKeyNone; }).catch(() => { status.textContent = ""; });
  const input = h("input", { type: "password", class: "field mono", autocomplete: "off", spellcheck: "false", placeholder: w.aiKeyPlaceholder, "aria-label": w.aiKey });
  const send = async (key, done) => {
    try {
      await api("POST", "/api/v1/ai/key", { key });
      input.value = "";
      status.textContent = key ? w.aiKeySet : w.aiKeyNone;
      toast(done);
    } catch (e) {
      if (e instanceof SignedOut) show("signed-out");
      toast(e.message, true);
    }
  };
  return h("li", {},
    h("span", { class: "row-main" }, h("b", {}, w.aiKey), h("small", {}, w.aiKeyAbout), status, h("small", { class: "key mono" }, ".horizon/ai-key")),
    h("span", { class: "row-actions", style: "opacity:1" },
      input,
      button(w.aiKeySave, () => input.value.trim() && send(input.value.trim(), w.aiKeySaved), { kind: "primary" }),
      button(w.aiKeyClear, () => send("", w.aiKeyCleared), { kind: "ghost" })));
}

function renderPlainSettings() {
  if (!state.config) return;
  const bySection = new Map(), experiments = [];
  for (const [section, key, value] of settingRows()) {
    const locked = LOCKED.includes(section);
    const help = helpFor(key);
    const row = h(
      "li", {},
      h("span", { class: "row-main" },
        h("b", {}, help.name),
        help.about && h("small", {}, help.about),
        help.tip && h("small", { class: "tip" }, help.tip),
        locked && h("small", {}, words().locked),
        h("small", { class: "key mono" }, key)),
      settingInput(key, value, locked, help.choices),
    );
    if (isExperiment(key)) experiments.push(row);
    else {
      if (!bySection.has(section)) bySection.set(section, []);
      bySection.get(section).push(row);
    }
  }
  if (!bySection.has("ai")) bySection.set("ai", []);
  bySection.get("ai").push(aiKeyRow());
  const cards = [];
  // The order the help lists the sections in (server and world first); others after, as they come.
  const order = Object.keys(HELP.sections);
  const rank = (s) => (order.includes(s) ? order.indexOf(s) : order.length);
  const sorted = [...bySection].sort((a, b) => rank(a[0]) - rank(b[0]));
  for (const [section, rows] of sorted) {
    cards.push(h("article", { class: "plate card plain" }, h("header", { class: "card-head" }, h("h2", {}, sectionName(section))), h("ul", { class: "rows" }, rows)));
  }
  if (experiments.length) {
    cards.push(h("article", { class: "plate card plain experiments" },
      h("header", { class: "card-head" }, h("h2", {}, words().experiments), h("span", { class: "chip" }, words().expNote)),
      h("ul", { class: "rows" }, experiments)));
  }
  $("settings-cards").replaceChildren(...cards);
}

// The file view: server.toml as it is, comments and all, in the panel's editor; saved through the files API, so
// the server checks it and keeps the old version.
async function loadSettingsFile() {
  try {
    const file = await api("GET", "/api/v1/files/read?path=server.toml");
    settings.file = { saved: file.text, modified: file.modified };
    $("settings-file-text").value = file.text;
    $("settings-file-text").readOnly = !file.editable;
    settingsFileCheck(file.editable ? "" : "Read only here.", true);
    settingsFileChanged();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    settingsFileCheck(e.message, false);
  }
}

function settingsFileCheck(text, ok) {
  $("settings-file-check").textContent = text;
  $("settings-file-check").className = "file-check " + (ok ? "ok" : "bad");
}

function settingsFileChanged() {
  const dirty = $("settings-file-text").value !== settings.file.saved;
  $("settings-file-dirty").hidden = !dirty;
  $("settings-save").disabled = !dirty;
}

async function saveSettingsFile() {
  const text = $("settings-file-text").value;
  try {
    const reply = await api("POST", "/api/v1/files/write", { path: "server.toml", text, modified: settings.file.modified });
    settings.file = { saved: text, modified: reply.modified };
    settingsFileCheck(reply.check + (reply.restart ? " · applies after a restart" : ""), true);
    toast("Saved server.toml.");
    settingsFileChanged();
    await loadConfig();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    settingsFileCheck(e.message, false);
  }
}

function renderRawSettings() {
  const config = state.config;
  if (!config) return;
  const plain = [], experiments = [];
  for (const [section, key, value] of settingRows()) {
    const locked = LOCKED.includes(section);
    const row = h(
      "li", {}, h("span", { class: "row-main" }, h("b", { class: "mono" }, key), locked && h("small", {}, "edit server.toml on the server")),
      settingInput(key, value, locked, HELP.keys[key] && HELP.keys[key].choices),
    );
    (isExperiment(key) ? experiments : plain).push([section, row]);
  }
  plain.push(["ai", aiKeyRow()]);
  const cards = [];
  if (experiments.length) {
    cards.push(h("article", { class: "plate card experiments" },
      h("header", { class: "card-head" }, h("h2", {}, "Experiments"), h("span", { class: "chip" }, "change how the game behaves · off by default")),
      h("ul", { class: "rows" }, experiments.map(([, row]) => row))));
  }
  const bySection = new Map();
  for (const [section, row] of plain) {
    if (!bySection.has(section)) bySection.set(section, []);
    bySection.get(section).push(row);
  }
  for (const [section, rows] of bySection) {
    cards.push(h("article", { class: "plate card" }, h("header", { class: "card-head" }, h("h2", {}, cap(section))), h("ul", { class: "rows" }, rows)));
  }
  $("settings-cards").replaceChildren(...cards);
}

async function saveSettings() {
  if (settings.mode === "file") return saveSettingsFile();
  const changes = { ...settings.changes };
  const reply = await act("PATCH", "/api/v1/config", { changes }, "Saved.");
  if (!reply) return;
  if (reply.restart && reply.restart.length) toast(`Saved. ${reply.restart.length} setting(s) apply after a restart.`);
  await loadConfig();
  renderSettings();
}

// --- Files --------------------------------------------------------------------------------------------

const files = { loaded: false, folder: "", path: null, modified: 0, saved: "", editable: false };

async function openFolder(folder) {
  try {
    const listing = await api("GET", `/api/v1/files?path=${encodeURIComponent(folder)}`);
    files.loaded = true;
    files.folder = listing.path;
    $("files-path").textContent = "/" + listing.path;
    $("files-up").hidden = !listing.path;
    fill("files", "no-files", listing.entries.map((e) => {
      const full = listing.path ? `${listing.path}/${e.name}` : e.name;
      const open = e.dir ? () => openFolder(full) : () => openFile(full);
      return h(
        "li", { class: full === files.path ? "selected" : "" },
        h("span", { class: "file-icon" }, icon(e.dir ? "folder-01" : "copy-01")),
        h("span", { class: "row-main" }, h("b", {}, e.name), h("small", {}, e.dir ? "folder" : `${bytes(e.bytes)}${e.editable ? "" : " · download only"}`)),
        h("span", { class: "row-actions" }, e.dir || e.editable
          ? button(e.dir ? "Open" : "Edit", open, { kind: "ghost" })
          : button("Download", () => download(full), { kind: "ghost" })),
      );
    }));
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    toast(e.message, true);
  }
}

function download(path) {
  const a = h("a", { href: `/api/v1/files/download?path=${encodeURIComponent(path)}`, download: path.split("/").pop() });
  document.body.append(a);
  a.click();
  a.remove();
}

function fileChanged() {
  const dirty = files.editable && $("file-text").value !== files.saved;
  $("file-dirty").hidden = !dirty;
  $("file-save").disabled = !dirty;
}

function fileCheck(text, ok) {
  $("file-check").textContent = text;
  $("file-check").className = "file-check " + (ok ? "ok" : "bad");
}

async function openFile(path, version) {
  if (files.path && !$("file-dirty").hidden && !(await ask({ title: "Discard the changes?", text: `${files.path} has changes that aren't saved.`, ok: "Discard", danger: true }))) return;
  try {
    const query = `path=${encodeURIComponent(path)}` + (version ? `&version=${encodeURIComponent(version)}` : "");
    const file = await api("GET", `/api/v1/files/read?${query}`);
    files.path = path;
    files.modified = file.modified;
    files.editable = file.editable && !version;
    files.saved = version ? "" : file.text;
    $("file-name").textContent = version ? `${path} · older version` : path;
    $("file-restart").hidden = !file.restart;
    $("file-text").value = file.text;
    $("file-text").readOnly = !files.editable;
    $("file-versions").hidden = true;
    fileCheck(version ? "An older version: copy what you need, or open the file again." : (file.editable ? "" : "Read only here."), true);
    $("file-viewer").hidden = false;
    fileChanged();
    openFolder(files.folder);
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    toast(e.message, true);
  }
}

async function saveFile() {
  const text = $("file-text").value;
  try {
    const reply = await api("POST", "/api/v1/files/write", { path: files.path, text, modified: files.modified });
    files.modified = reply.modified;
    files.saved = text;
    fileCheck(reply.check + (reply.restart ? " · applies after a restart" : ""), true);
    toast(`Saved ${files.path}.`);
    fileChanged();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    fileCheck(e.message, false);
  }
}

async function showHistory() {
  try {
    const list = await api("GET", `/api/v1/files/history?path=${encodeURIComponent(files.path)}`);
    const rows = list.versions.map((v) => h(
      "li", {}, h("span", { class: "row-main" }, h("b", {}, dateFormat.format(new Date(v.time))), h("small", {}, bytes(v.bytes))),
      h("span", { class: "row-actions" }, button("Open", () => openFile(files.path, v.version), { kind: "ghost" })),
    ));
    $("file-versions").replaceChildren(...rows);
    $("file-versions").hidden = !rows.length;
    if (!rows.length) toast("No older versions yet.");
  } catch (e) {
    toast(e.message, true);
  }
}

// --- Journal --------------------------------------------------------------------------------------------

function journalText(entry) {
  const body = entry.body && typeof entry.body === "object" ? entry.body : {};
  const words = Object.entries(body).map(([k, v]) => `${k}: ${typeof v === "object" ? JSON.stringify(v) : v}`);
  return words.join(" · ");
}

function renderJournal() {
  fill("journal", "journal-none", state.journal.map((e) => h(
    "li", {},
    h("span", { class: "row-main" },
      h("b", {}, e.action),
      h("small", {}, [journalText(e), `${e.actor === "panel" ? "Panel" : "API"} · ${dateFormat.format(new Date(e.time))}`].filter(Boolean).join(" — "))),
    h("span", { class: e.status >= 400 ? "tag danger" : "tag" }, e.status >= 400 ? `Failed (${e.status})` : "Done"),
  )));
}

async function refreshJournal() {
  try {
    state.journal = (await api("GET", "/api/v1/audit?limit=200")).actions || [];
    renderJournal();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
  }
}

// --- Polling --------------------------------------------------------------------------------------------

async function refreshLists() {
  try {
    const [players, backups, crashes] = await Promise.all([
      api("GET", "/api/v1/players"),
      api("GET", "/api/v1/backups"),
      api("GET", "/api/v1/crash-reports"),
    ]);
    state.players = players;
    state.crashes = crashes.reports || [];
    const key = JSON.stringify(backups.backups);
    if (key !== JSON.stringify(state.backups)) {
      state.backups = backups.backups;
      renderBackups();
    }
    renderPlayers();
    renderOnline();
    renderCrashes();
    renderFacts();
    if (page === "journal") refreshJournal();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
  }
}

async function loadConfig() {
  try {
    state.config = (await api("GET", "/api/v1/config")).config;
    renderFacts();
    renderBackups();
    route();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
  }
}

let ticks = 0;
let wasDown = false;
async function poll() {
  try {
    const [status, metrics, logs] = await Promise.all([
      api("GET", "/api/v1/status"),
      api("GET", `/api/v1/metrics?since=${state.metricsSince}`),
      api("GET", `/api/v1/logs?since=${state.logNext}`),
    ]);
    show("app");
    if (wasDown || !state.config) {
      wasDown = false;
      await loadConfig();
    }
    for (const s of metrics.samples) {
      state.samples.push(s);
      state.metricsSince = s.t;
    }
    state.samples.splice(0, Math.max(0, state.samples.length - 600));
    renderStatus(status);
    renderCharts();
    if (page === "load") {
      await refreshMinutes();
      renderLoad();
    }
    state.logNext = logs.next;
    appendLog(logs.lines);
    if (ticks++ % 5 === 0) await refreshLists();
    if (ticks % 30 === 0) loadConfig();
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    else {
      wasDown = true;
      show(state.status ? "app" : "gone");
      if (state.status) {
        $("phase").textContent = "not answering";
        $("phase").className = "state down";
      }
    }
  }
}

// --- Wiring ---------------------------------------------------------------------------------------------

function setUp() {
  window.addEventListener("hashchange", route);
  window.addEventListener("resize", renderCharts);

  $("start").addEventListener("click", () => act("POST", "/api/v1/start", undefined, "Starting…"));
  $("restart").addEventListener("click", async () => {
    if (await ask({ title: "Restart the game?", text: "Players are disconnected for a moment and can join again once it's up.", ok: "Restart" })) {
      await act("POST", "/api/v1/restart", undefined, "Restarting…");
    }
  });
  $("stop").addEventListener("click", async () => {
    if (await ask({ title: "Stop the server?", text: "The game saves and stops, and this panel goes with it. Start it again on the server with horizon-server start.", ok: "Stop", danger: true })) {
      await act("POST", "/api/v1/stop", undefined, "Stopping…");
    }
  });
  $("update-button").addEventListener("click", async () => {
    const update = state.status && state.status.update;
    if (!update || !update.available) return;
    if (await ask({ title: `Update to ${update.available}?`, text: `The world is backed up, then the game restarts on the new release. If it doesn't come up, the server goes back to ${update.installed} by itself.`, ok: "Update" })) {
      await act("POST", "/api/v1/update", {}, "Updating…");
    }
  });
  $("sign-out").addEventListener("click", async () => {
    await fetch("/logout", { method: "POST", credentials: "same-origin", headers: { "X-Horizon": "1" } }).catch(() => {});
    show("signed-out");
  });

  // Players.
  $("ban-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const target = event.target.target.value.trim();
    const reason = event.target.reason.value.trim() || undefined;
    const duration = event.target.duration.value;
    const reply = duration
      ? await act("POST", "/api/v1/players/tempban", { name: target, duration, reason }, `Banned ${target} for ${duration}.`)
      : await act("POST", "/api/v1/players/ban", { name: target, reason }, `Banned ${target}.`);
    if (reply) {
      event.target.reset();
      refreshLists();
    }
  });
  $("ban-ip-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const ip = event.target.ip.value.trim();
    const reason = event.target.reason.value.trim() || undefined;
    if (await act("POST", "/api/v1/players/ban-ip", { ip, reason }, `Banned ${ip}.`)) {
      event.target.reset();
      refreshLists();
    }
  });

  // World.
  const worldButtons = (id, path, key, choices) => $(id).replaceChildren(...choices.map(([value, label]) =>
    button(label, () => act("POST", path, { [key]: value }, `${label}.`), { kind: "ghost", small: false })));
  worldButtons("time-buttons", "/api/v1/world/time", "value", [["day", "Day"], ["noon", "Noon"], ["night", "Night"], ["midnight", "Midnight"]]);
  worldButtons("weather-buttons", "/api/v1/world/weather", "kind", [["clear", "Clear"], ["rain", "Rain"], ["thunder", "Thunder"]]);
  $("gamerules").replaceChildren(...["keep_inventory", "advance_time", "advance_weather", "spawn_mobs", "mob_griefing", "pvp", "natural_health_regeneration", "players_sleeping_percentage", "random_tick_speed", "immediate_respawn", "fall_damage", "fire_damage", "show_death_messages", "show_advancement_messages", "respawn_radius"].map((r) => h("option", { value: r })));
  $("gamerule-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const rule = event.target.rule.value.trim();
    const text = event.target.value.value.trim();
    const value = text === "true" ? true : text === "false" ? false : /^-?\d+$/.test(text) ? Number(text) : null;
    if (value === null) return toast("The value is true, false or a whole number.", true);
    if (await act("POST", "/api/v1/world/gamerule", { rule, value }, `${rule} = ${text}.`)) event.target.reset();
  });

  // Console.
  $("log").addEventListener("scroll", () => scrollLog(false));
  $("jump").addEventListener("click", () => scrollLog(true));
  $("command-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const line = $("command").value.trim().replace(/^\//, "");
    if (!line) return;
    $("command").value = "";
    history.push(line);
    historyAt = history.length;
    appendLog([`> ${line}`]);
    scrollLog(true);
    try {
      const reply = await api("POST", "/api/v1/command", { line });
      const output = (reply.output || []).join("\n");
      if (output) appendLog(output.split("\n").map((l) => `  ${l}`));
    } catch (e) {
      toast(e.message, true);
    }
  });
  $("command").addEventListener("keydown", (event) => {
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    historyAt = Math.max(0, Math.min(history.length, historyAt + (event.key === "ArrowUp" ? -1 : 1)));
    $("command").value = history[historyAt] || "";
  });

  // Backups.
  $("backup-form").addEventListener("submit", async (event) => {
    event.preventDefault();
    const name = $("backup-name").value.trim();
    toast("Backing up…");
    const made = await act("POST", "/api/v1/backups", name ? { name } : {}, "Backed up.");
    if (made) {
      toast(`Backed up to backups/${made.name}`);
      $("backup-name").value = "";
      refreshLists();
    }
  });

  // Crash reports.
  for (const b of document.querySelectorAll("#load-window button")) {
    b.addEventListener("click", () => {
      load.window = +b.dataset.seconds;
      renderLoad();
    });
  }
  $("settings-save").addEventListener("click", saveSettings);
  for (const b of $("settings-mode").querySelectorAll("button")) {
    b.addEventListener("click", async () => {
      if (b.dataset.mode === settings.mode) return;
      const dirty = settings.mode === "file" ? $("settings-file-text").value !== settings.file.saved : Object.keys(settings.changes).length > 0;
      if (dirty && !(await ask({ title: "Discard the changes?", text: "They aren't saved.", ok: "Discard", danger: true }))) return;
      settings.mode = b.dataset.mode;
      localStorage.setItem("settingsMode", settings.mode);
      renderSettings();
    });
  }
  $("settings-lang").addEventListener("click", () => {
    settings.lang = settings.lang === "ru" ? "en" : "ru";
    localStorage.setItem("settingsLang", settings.lang);
    renderSettings();
  });
  $("settings-file-text").addEventListener("input", settingsFileChanged);
  $("settings-file-reload").addEventListener("click", loadSettingsFile);
  $("files-up").addEventListener("click", () => openFolder(files.folder.split("/").slice(0, -1).join("/")));
  $("file-text").addEventListener("input", fileChanged);
  $("file-save").addEventListener("click", saveFile);
  $("file-history").addEventListener("click", showHistory);
  $("file-download").addEventListener("click", () => files.path && download(files.path));
  $("crash-copy").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText($("crash-text").textContent);
      toast("Copied the report.");
    } catch (e) {
      toast("Couldn't copy: select the text instead.", true);
    }
  });

  route();
  poll();
  setInterval(poll, 1000);
}

document.addEventListener("DOMContentLoaded", setUp);

// --- Assistant -----------------------------------------------------------------------------------------
// POST /api/v1/ai/chat: the server keeps no conversation; the page sends back the messages it was given.

const assistant = { messages: [], pending: [], busy: false };

async function aboutAssistant() {
  try {
    const about = await api("GET", "/api/v1/ai");
    $("ai-state").textContent = about.on
      ? `${about.model} · ${about.local ? "on this computer" : about.provider}${about.key || about.local ? "" : " · no key: put it in .horizon/ai-key"}`
      : about.why;
    $("ai-send").disabled = !about.on;
  } catch (e) {
    $("ai-state").textContent = e.message;
  }
}

function chatLine(who, text, cls) {
  const chat = $("ai-chat");
  chat.append(h("div", { class: `bubble ${cls || who}` }, h("span", { class: "who" }, who === "you" ? "You" : who === "ai" ? "Assistant" : ""), text));
  chat.scrollTop = chat.scrollHeight;
}

function showAnswer(answer) {
  assistant.messages = answer.messages || [];
  for (const a of answer.actions || []) {
    chatLine("tool", `${a.declined ? "Declined" : a.failed ? "Failed" : "Ran"}: ${a.tool} ${JSON.stringify(a.input)}`, "tool");
  }
  if (answer.reply) chatLine("ai", answer.reply);
  assistant.pending = answer.pending || [];
  if (!assistant.pending.length) return;
  const asks = assistant.pending.filter((p) => p.asks);
  const approved = new Set(asks.map((p) => p.id));
  const card = h("div", { class: "bubble confirm" },
    h("strong", null, "Confirm before it runs:"),
    asks.map((p) => h("label", { class: "check" },
      h("input", { type: "checkbox", checked: true, onchange: (e) => (e.target.checked ? approved.add(p.id) : approved.delete(p.id)) }),
      ` ${p.tool} `, h("code", null, JSON.stringify(p.input)))),
    h("div", { class: "actions" },
      h("button", { type: "button", class: "primary", onclick: () => { card.remove(); decide([...approved]); } }, "Run the checked ones"),
      h("button", { type: "button", onclick: () => { card.remove(); decide([]); } }, "Decline all")));
  $("ai-chat").append(card);
  $("ai-chat").scrollTop = $("ai-chat").scrollHeight;
}

async function talk(body) {
  if (assistant.busy) return;
  assistant.busy = true;
  $("ai-send").disabled = true;
  const thinking = h("div", { class: "bubble ai muted" }, "Thinking…");
  $("ai-chat").append(thinking);
  try {
    showAnswer(await api("POST", "/api/v1/ai/chat", { messages: assistant.messages, ...body }));
  } catch (e) {
    if (e instanceof SignedOut) show("signed-out");
    chatLine("tool", e.message, "error");
  } finally {
    thinking.remove();
    assistant.busy = false;
    $("ai-send").disabled = false;
  }
}

function decide(approve) {
  const pending = assistant.pending;
  assistant.pending = [];
  talk({ pending, approve });
}

$("ai-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const text = $("ai-text").value.trim();
  if (!text || assistant.pending.length) return;
  $("ai-text").value = "";
  chatLine("you", text);
  talk({ text });
});
$("ai-new").addEventListener("click", () => {
  assistant.messages = [];
  assistant.pending = [];
  $("ai-chat").replaceChildren();
});
