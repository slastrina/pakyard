// Pakyard's window: the sources pane on the left, the selected source on the right, and an
// activity drawer that follows every command as it runs.

import { LANGUAGES, locale, setLanguage, tr, translate } from "./i18n.js";
import { keepFocus, polish } from "./a11y.js";

const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;
const dialog = T.dialog;

const $ = (sel, root = document) => root.querySelector(sel);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// Everything drawn passes through here before it's painted: translated, then named for
// screen readers.
new MutationObserver((changes) => {
  const roots = new Set();
  for (const c of changes) {
    if (c.type === "characterData") translate(c.target);
    else for (const n of c.addedNodes) if (n.isConnected) roots.add(n);
  }
  for (const n of roots) {
    translate(n);
    polish(n);
  }
}).observe(document.body, { childList: true, subtree: true, characterData: true });

// ── State ───────────────────────────────────────────────────────────────────────────
const state = {
  snap: null, // apps, workspaces, settings, platform
  managers: [], // detected package managers
  view: { kind: "updates" },
  cache: new Map(), // "id|dir|what" → { status, data, error, at }
  tasks: new Map(), // task id → { title, lines, done, ok, scope }
  running: new Set(), // runKey()s of changes in flight
  progress: new Map(), // app id → { stage, received, total }
  preview: null,
  previewBusy: false,
  filter: "",
  search: "",
};

const GLYPHS = {
  softwareupdate: ["", "#6e6e73"],
  windowsupdate: ["", "#0078d4"],
  msstore: ["MS", "#5a4fcf"],
  fwupd: ["FW", "#5f6b7a"],
  ubuntu: ["Ub", "#e95420"],
  zypper: ["zy", "#5a9e2f"],
  brew: ["Hb", "#c4813a"],
  mas: ["AS", "#3b82f6"],
  winget: ["wg", "#2f6fcf"],
  choco: ["Ch", "#7a4b2a"],
  scoop: ["Sc", "#4f8f6a"],
  apt: ["ap", "#b5464e"],
  dnf: ["df", "#3c6eb4"],
  pacman: ["pm", "#1793d1"],
  flatpak: ["Fp", "#4a90d9"],
  snap: ["Sn", "#e0662f"],
  npm: ["np", "#c53635"],
  pnpm: ["pn", "#d18f1d"],
  yarn: ["Yn", "#2c8ebb"],
  pip: ["pi", "#3b73a8"],
  pipx: ["px", "#5a6cb0"],
  poetry: ["Po", "#4d5bce"],
  uv: ["uv", "#7c52d1"],
  cargo: ["Rs", "#b7410e"],
  gem: ["Gm", "#b3261e"],
};

const SYS_ICON = '<svg viewBox="0 0 20 20" style="width:14px;height:14px"><rect x="3" y="4" width="14" height="10" rx="1.5" fill="none" stroke="#fff" stroke-width="1.6"/><path d="M7.5 17h5M10 14v3" stroke="#fff" stroke-width="1.6" stroke-linecap="round"/></svg>';
const glyph = (id) => {
  const [t, c] = GLYPHS[id] || [id.slice(0, 2), "#666"];
  return `<span class="glyph" style="background:${c}">${t ? esc(t) : SYS_ICON}</span>`;
};

const mgrMeta = (id) => state.managers.find((m) => m.id === id);
const visibleManagers = () =>
  state.managers.filter((m) => m.available && m.global && !state.snap.settings.hiddenManagers.includes(m.id));
// Shown, but left out of Check again, the scheduled checks and the Updates page: opening
// its page still checks it.
const isUnchecked = (id) => (state.snap.settings.uncheckedManagers || []).includes(id);
const checkedManagers = () => visibleManagers().filter((m) => !isUnchecked(m.id));
const systemManagers = () => visibleManagers().filter((m) => m.system);
const packageManagers = () => visibleManagers().filter((m) => !m.system);
const workspace = (id) => state.snap.workspaces.find((w) => w.id === id);
const isMobile = () => state.snap?.platform.os === "android";

// ── Small helpers ───────────────────────────────────────────────────────────────────
function toast(msg, bad = false, onClick = null) {
  const el = document.createElement("div");
  el.className = "toast" + (bad ? " bad" : "");
  el.textContent = msg;
  if (bad) el.setAttribute("role", "alert");
  if (onClick) {
    el.classList.add("link");
    el.setAttribute("role", "button");
    el.onclick = () => { el.remove(); onClick(); };
  }
  $("#toasts").appendChild(el);
  setTimeout(() => el.remove(), bad ? 7000 : 3500);
}

function ago(secs) {
  if (!secs) return "never";
  const d = Date.now() / 1000 - secs;
  if (d < 60) return "just now";
  if (d < 3600) return `${Math.floor(d / 60)}m ago`;
  if (d < 86400) return `${Math.floor(d / 3600)}h ago`;
  return `${Math.floor(d / 86400)}d ago`;
}

function size(n) {
  if (!n) return "";
  const u = ["B", "KB", "MB", "GB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) (n /= 1024), i++;
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
}

function newer(latest, installed) {
  if (!latest || !installed) return false;
  const p = (v) => String(v).match(/\d+/g)?.map(Number) || [];
  const a = p(latest), b = p(installed);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] || 0) !== (b[i] || 0)) return (a[i] || 0) > (b[i] || 0);
  }
  return false;
}

// Casks append build ids after a comma ("4.103.0,249122"): show the human part.
const short = (v) => (v == null ? v : String(v).split(",")[0]);

function verCell(version, latest, showArrow) {
  version = short(version);
  latest = short(latest);
  if (showArrow && latest && latest !== version) {
    return `<span class="ver">${esc(version || "–")}<span class="arrow">→</span><span class="new">${esc(latest)}</span></span>`;
  }
  return `<span class="ver">${esc(version || latest || "")}</span>`;
}

const spinner = '<span class="spin"></span>';

// ── Modal ───────────────────────────────────────────────────────────────────────────
let modalPops = 0;
let modalFinish = null; // closes the open dialog
window.addEventListener("popstate", () => {
  if (modalPops) return void modalPops--;
  modalFinish?.(null, true);
});

// One dialog element, so one dialog at a time: the next waits until the last has really
// closed. Closing is asynchronous (the close event, then our history.back()), and a dialog
// opened straight from another one's button ("Stop tracking" → "Are you sure?") would
// otherwise get the old one's close event and vanish as if cancelled.
// When nothing is closing, a dialog opens straight away (so code right after modal() finds it
// in the page; `onOpen(dlg)` works either way).
let modalBusy = false;
const modalQueue = [];

function modal(opts) {
  return new Promise((resolve) => {
    const open = () => {
      modalBusy = true;
      openModal(opts, () => {
        const next = modalQueue.shift();
        if (next) next();
        else modalBusy = false;
      }).then(resolve);
    };
    if (modalBusy) modalQueue.push(open);
    else open();
  });
}

function openModal({ title, sub = "", body = "", actions = [], onOpen }, release) {
  const dlg = $("#modal");
  const back = document.activeElement; // where the keyboard was
  dlg.innerHTML = `
    <button class="modal-x" aria-label="Close" title="Close">×</button>
    <div class="modal-head"><h3 id="modal-title">${esc(title)}</h3>${sub ? `<p>${sub}</p>` : ""}</div>
    <div class="modal-body">${body}</div>
    <div class="modal-foot"></div>`;
  return new Promise((resolve) => {
    // Every way out comes through here once: a button, ×, the backdrop, Esc, or Back.
    // It doesn't rely on the dialog's close event, which arrives later (or not at all).
    let finished = false;
    const finish = (v, popped = false) => {
      if (finished) return;
      finished = true;
      dlg.onclose = null;
      delete dlg.close; // back to the real one
      if (modalFinish === finish) modalFinish = null;
      if (dlg.open) HTMLDialogElement.prototype.close.call(dlg);
      if (back?.isConnected) back.focus?.({ preventScroll: true });
      if (!popped) {
        modalPops++; // our own history.back(), not the user's
        // The next dialog waits for this to land, so its own history entry isn't undone.
        let t;
        const landed = (late) => {
          clearTimeout(t);
          window.removeEventListener("popstate", landed);
          if (late === true && modalPops) modalPops--; // it never came: don't swallow a real Back later
          release();
        };
        t = setTimeout(() => landed(true), 400);
        window.addEventListener("popstate", landed);
        history.back();
      } else release();
      resolve(v);
    };
    modalFinish = finish;
    const foot = $(".modal-foot", dlg);
    for (const a of actions) {
      const b = document.createElement("button");
      b.className = "btn " + (a.kind || "");
      b.textContent = a.label;
      b.onclick = () => finish(a.value === undefined ? a.label : typeof a.value === "function" ? a.value(dlg) : a.value);
      foot.appendChild(b);
    }
    $(".modal-x", dlg).onclick = () => finish(null);
    // A tap on the dimmed backdrop lands on the dialog element itself, outside its box.
    dlg.onclick = (e) => {
      if (e.target !== dlg) return;
      const r = dlg.getBoundingClientRect();
      if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) finish(null);
    };
    // Android's Back button (and gesture) goes back in history: give the dialog its own entry.
    history.pushState({ modal: true }, "");
    // Esc. The last dialog's close event can arrive after this one opened (Android): not ours.
    dlg.onclose = () => { if (!dlg.open) finish(null); };
    // Code that closes the dialog itself (dlg.close() in a row's button) finishes it too.
    dlg.close = () => finish(null);
    dlg.showModal();
    onOpen?.(dlg, finish);
  });
}

const confirmBox = (title, sub, label = "Remove") =>
  modal({ title, sub, actions: [{ label: "Cancel", value: "cancel", kind: "ghost" }, { label, value: true, kind: "primary" }] }).then(
    (v) => v === true
  );

// ── Cache of package lists ──────────────────────────────────────────────────────────
const key = (id, dir, what) => `${id}|${dir || ""}|${what}`;

async function load(id, dir, what, { force = false, query = "" } = {}) {
  const k = key(id, dir, what) + (query ? `|${query}` : "");
  const hit = state.cache.get(k);
  if (!force && hit && hit.status === "loading" && hit.promise) return hit.promise;
  if (!force && hit && (hit.status === "loading" || Date.now() - hit.at < 5 * 60 * 1000)) return hit;
  const entry = { status: "loading", data: hit?.data || [], at: Date.now() };
  state.cache.set(k, entry);
  rerender();
  let done;
  entry.promise = new Promise((r) => (done = r));
  try {
    const cmd = { list: "pm_list", outdated: "pm_outdated", search: "pm_search", sources: "pm_sources" }[what];
    const got = await invoke(cmd, { manager: id, dir: dir || null, query });
    entry.data = got.filter((p) => !p.held).sort((a, b) => urgency(b) - urgency(a));
    entry.held = got.filter((p) => p.held);
    entry.status = "ok";
  } catch (e) {
    entry.status = "error";
    entry.error = String(e);
  }
  entry.at = Date.now();
  rerender();
  renderNav();
  done(entry);
  return entry;
}

const cached = (id, dir, what, query = "") => state.cache.get(key(id, dir, what) + (query ? `|${query}` : ""));

function invalidate(id, dir) {
  for (const k of [...state.cache.keys()]) if (k.startsWith(`${id}|${dir || ""}|`)) state.cache.delete(k);
}

// ── Tasks ───────────────────────────────────────────────────────────────────────────
function taskFor(id, title) {
  if (!state.tasks.has(id)) state.tasks.set(id, { title, lines: [], done: false, ok: true, started: Date.now() });
  return state.tasks.get(id);
}

// Changes still running, so a redraw keeps their buttons locked until the process exits.
const runKey = (manager, dir, pkgId) => `${manager}|${dir || ""}|${pkgId || "*"}`;
function busy(manager, dir, pkgId) {
  return state.running.has(runKey(manager, dir, pkgId)) || state.running.has(runKey(manager, dir, null)) ||
    (!pkgId && [...state.running].some((k) => k.startsWith(`${manager}|${dir || ""}|`)));
}

// Package-manager changes wait their turn: one at a time per manager (and project), so they
// don't fight over its lock. Anything still waiting can be cancelled from the activity drawer
// or its row.
const lanes = new Map(); // lane → Promise of the last task in it
const queued = new Map(); // task id → { rk, cancel }

/// `call` runs something other than a package change in the manager's lane; `quiet` says
/// nothing when it works (one of many).
function runTask({ manager, dir, action, pkg, source, title, call, quiet }) {
  const whole = action === "upgradeall" || action === "refresh";
  if (source) pkg = { id: `source:${source.name}` };
  const rk = runKey(manager, dir, whole ? null : pkg?.id);
  if (state.running.has(rk)) {
    toast(`${title}: already queued`);
    return Promise.resolve(false);
  }
  state.running.add(rk);
  const id = `t${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
  const t = taskFor(id, title);
  t.scope = { manager, dir };
  t.rk = rk;
  if (action === "upgradeall" && FOLLOW[manager]) {
    t.follow = { done: new Set(), failed: new Set(), errors: new Map(), telling: null, current: null, total: 0, names: new Map() };
    for (const p of cached(manager, dir, "outdated")?.data || []) t.follow.names.set(tail(p.id), p.name);
    t.follow.total = t.follow.names.size;
  }
  const lane = `${manager}|${dir || ""}`;
  const before = lanes.get(lane);
  t.queued = !!before;
  let cancelled = false;
  if (t.queued) queued.set(id, { rk, cancel: () => (cancelled = true) });
  const run = (async () => {
    if (before) await before.catch(() => {});
    queued.delete(id);
    if (cancelled) return false;
    t.queued = false;
    t.started = Date.now();
    renderActivity();
    rerender();
    let ok = true;
    let broke = false; // the command failed, as opposed to finishing without a change
    try {
      // A warning means it finished but nothing changed (an exit code of 0 isn't proof).
      const warning = await (call ? call(id) : invoke("pm_run", { task: id, manager, dir: dir || null, action, package: source ? null : pkg || null, source: source || null }));
      if (warning) {
        ok = false;
        toast(`${title}: ${warning}`, true);
      } else if (!quiet) toast(`${title}: done`);
    } catch (e) {
      ok = false;
      broke = true;
      toast(`${title}: ${e}`, true);
    }
    state.running.delete(rk);
    if (t.follow) {
      // Take what got through off the list now, rather than waiting for the reload.
      if (t.follow.current && ok) t.follow.done.add(t.follow.current);
      const e = cached(manager, dir, "outdated");
      if (e?.data) e.data = e.data.filter((p) => !t.follow.done.has(tail(p.id)));
    }
    if (!call) invalidate(manager, dir);
    rerender();
    renderNav();
    if (action === "upgradeall" && (broke || t.follow?.failed.size)) reportFailures(title, failuresOf(t), id);
    // Refresh the counts quietly.
    if (!call) load(manager, dir, "outdated");
    return ok;
  })();
  lanes.set(lane, run);
  run.finally(() => { if (lanes.get(lane) === run) lanes.delete(lane); });
  openActivity(true);
  renderActivity();
  rerender();
  return run;
}

/// Take a waiting task out of the queue.
function cancelTask(id) {
  const q = queued.get(id);
  const t = state.tasks.get(id);
  if (!q || !t) return;
  q.cancel();
  queued.delete(id);
  state.running.delete(q.rk);
  t.queued = false;
  t.done = true;
  t.ok = true;
  t.cancelled = true;
  renderActivity();
  rerender();
}

// Following an "update everything" from its output, so each row moves from Update to done
// as the manager gets through the list. Each follower reads one line and returns
// ["start", name], ["done", name?] (the current one when no name), ["fail", name?] or nothing.
const tail = (id) => String(id).toLowerCase().split("/").pop();
const FOLLOW = {
  brew(line) {
    let m;
    // "==> Upgrading git", "==> Upgrading firefox"; not "Upgrading 3 outdated packages:" or a dependency.
    if ((m = line.match(/^==> Upgrading (\S+)$/))) return ["start", m[1]];
    if ((m = line.match(/^🍺\s+(\S+) was successfully upgraded/))) return ["done", m[1]];
    if ((m = line.match(/^🍺\s+\S*\/Cellar\/([^/]+)\//))) return ["done", m[1]];
    if ((m = line.match(/^Error: (?:Cask '([^']+)'|([^\s:]+):)/))) return ["fail", m[1] || m[2]];
    if (/^Error:/.test(line)) return ["fail"];
    return null;
  },
};

function follow(t, raw) {
  const f = t.follow;
  if (!f) return false;
  const line = raw.replace(/\x1b\[[0-9;]*m/g, "").trimEnd();
  const read = FOLLOW[t.scope.manager]?.(line.trim());
  // An error's message can run over the next few lines: keep them with it.
  if (!read) {
    if (f.telling && line.trim() && f.errors.get(f.telling).length < 15) f.errors.get(f.telling).push(line);
    return false;
  }
  f.telling = null;
  const [what, name] = read;
  const n = name ? tail(name) : f.current;
  if (what === "start") {
    // The next one starting means the last one got through.
    if (f.current && !f.failed.has(f.current)) f.done.add(f.current);
    f.current = n;
  } else if (n) {
    if (what === "fail") {
      if (!f.errors.has(n)) f.errors.set(n, []);
      f.errors.get(n).push(line.trim());
      f.telling = n;
    }
    (what === "done" ? f.done : f.failed).add(n);
    if (what === "done") f.failed.delete(n);
    if (n === f.current) f.current = null;
  }
  return true;
}

/// The running "update everything" being followed for this manager, if there is one.
function following(manager, dir) {
  for (const t of state.tasks.values()) {
    if (t.follow && !t.done && !t.queued && t.scope.manager === manager && (t.scope.dir || "") === (dir || "")) return t.follow;
  }
  return null;
}

const isQueued = (manager, dir, pkgId) => [...queued.values()].some((q) => q.rk === runKey(manager, dir, pkgId));

/// "Update all" for one manager: one command when it has one, otherwise each package in turn
/// (pip), every one queued so the rest can be cancelled.
async function updateAll(m, dir, label) {
  // With something held, "update everything" would move it: the rest go one by one.
  const held = state.snap.settings.held.some((h) => h.manager === m.id && (h.dir || "") === (dir || "")) || !!cached(m.id, dir, "outdated")?.held?.length;
  if (m.upgradeAll !== false && !held) return runTask({ manager: m.id, dir, action: "upgradeall", title: `Updating everything (${label})` });
  const pkgs = cached(m.id, dir, "outdated")?.data || [];
  const since = Date.now();
  const results = await Promise.all(pkgs.map((pkg) => runTask({ manager: m.id, dir, action: "upgrade", pkg, title: `Updating ${pkg.name} (${label})` })));
  // One dialog for everything that didn't update, rather than a toast each.
  const failed = [...state.tasks.entries()]
    .filter(([, t]) => t.scope?.manager === m.id && (t.scope.dir || "") === (dir || "") && t.started >= since && t.done && !t.ok && !t.cancelled)
    .map(([id, t]) => ({ name: t.title.replace(/^Updating (.*) \(.*\)$/, "$1"), lines: errorLines(t.lines), id }));
  if (failed.length) reportFailures(`Updating everything (${label})`, failed);
  return results.every(Boolean);
}

/// The part of a log that says what went wrong: from the first error line on, or the end.
function errorLines(lines) {
  const clean = lines.map((l) => l.replace(/\x1b\[[0-9;]*m/g, "")).filter((l) => l.trim() && !l.startsWith("$ "));
  const at = clean.findIndex((l) => /^\s*(error|fatal|failed)\b/i.test(l) || /^Error:|^ERROR/.test(l));
  return (at >= 0 ? clean.slice(at, at + 12) : clean.slice(-8));
}

/// What failed in a whole-manager update: each package Homebrew named, or the log's error.
function failuresOf(t) {
  const f = t.follow;
  if (f?.failed.size) {
    return [...f.failed].map((n) => ({ name: f.names.get(n) || n, lines: f.errors.get(n) || [] }));
  }
  return [{ name: null, lines: errorLines(t.lines) }];
}

/// Tell the user, in a dialog, what didn't update and why, with a way to the full log.
function reportFailures(title, items, taskId) {
  const named = items.filter((i) => i.name);
  const body = items
    .map((i) => `<div class="fail-item">${i.name ? `<div class="name">${esc(i.name)}</div>` : ""}${i.lines.length ? `<pre class="fail-log">${esc(i.lines.join("\n"))}</pre>` : '<p class="meta">No error message: see the full output.</p>'}</div>`)
    .join("");
  modal({
    title: named.length ? `${named.length} didn't update` : "The update failed",
    sub: esc(title.replace(/^Updating everything \((.*)\)$/, "$1")) + (named.length ? ". Everything else went through." : ""),
    body,
    actions: [{ label: "Show full output", value: "log", kind: "ghost" }, { label: "OK", value: true, kind: "primary" }],
  }).then((v) => {
    if (v !== "log") return;
    openActivity(true);
    const pre = taskId ? document.getElementById(`log-${taskId}`) : null;
    pre?.scrollIntoView({ block: "nearest" });
  });
}

function openActivity(open) {
  const el = $("#activity");
  el.hidden = state.tasks.size === 0;
  if (open !== undefined) el.classList.toggle("open", open);
  $("#activity-bar").setAttribute("aria-expanded", String(el.classList.contains("open")));
}

function renderActivity() {
  const el = $("#activity");
  el.hidden = state.tasks.size === 0;
  const tasks = [...state.tasks.entries()].reverse();
  const waiting = tasks.filter(([, t]) => t.queued);
  const running = tasks.filter(([, t]) => !t.done && !t.queued);
  const failed = tasks.filter(([, t]) => t.done && !t.ok).length;
  const unchanged = tasks.filter(([, t]) => t.done && t.warn).length;
  const shown = tasks.filter(([, t]) => !t.cancelled);
  $("#activity-dot").className = "dot" + (running.length || waiting.length ? " busy" : failed ? " bad" : unchanged ? " warn" : "");
  $("#activity-summary").textContent = running.length || waiting.length
    ? [running.length ? `${running.length} running · ${running[0][1].title}` : "", waiting.length ? `${waiting.length} queued` : ""].filter(Boolean).join(" · ")
    : `${shown.length} finished${failed ? ` · ${failed} failed` : ""}${unchanged ? ` · ${unchanged} didn't change` : ""}`;
  // Running first, then the queue in the order it'll run, then what's finished.
  const order = [...running, ...waiting.reverse(), ...shown.filter(([, t]) => t.done)];
  $("#activity-body").innerHTML = (waiting.length > 1 ? `<div class="task-queue-bar"><span>${waiting.length} waiting</span><button class="btn small ghost" data-cancel-all>Cancel all waiting</button></div>` : "") + order
    .slice(0, 12 + waiting.length)
    .map(
      ([id, t]) => t.queued
        ? `<div class="task queued"><div class="task-head"><span class="tag">queued</span><span class="grow">${esc(t.title)}</span><button class="btn small ghost" data-cancel="${esc(id)}">Cancel</button></div></div>`
        : `
      <div class="task">
        <div class="task-head">${t.done ? (t.warn ? '<span class="tag warn" title="It finished without an error, but nothing changed">no change</span>' : t.ok ? '<span class="tag good">done</span>' : '<span class="tag bad">failed</span>') : spinner}
          <span>${esc(t.title)}${t.follow && !t.done && t.follow.total ? ` · ${Math.min(t.follow.done.size + t.follow.failed.size, t.follow.total)} of ${t.follow.total}` : ""}</span></div>
        <pre id="log-${esc(id)}">${esc(t.lines.slice(-400).join("\n"))}</pre>
      </div>`
    )
    .join("");
  for (const b of $("#activity-body").querySelectorAll("[data-cancel]")) b.onclick = () => cancelTask(b.dataset.cancel);
  const all = $("#activity-body").querySelector("[data-cancel-all]");
  if (all) all.onclick = () => { for (const id of [...queued.keys()]) cancelTask(id); };
  for (const pre of $("#activity-body").querySelectorAll("pre")) pre.scrollTop = pre.scrollHeight;
}

// ── Sources pane ────────────────────────────────────────────────────────────────────
function navItem({ view, label, icon, badge, active, sub, dim }) {
  return `<button${active ? ' aria-current="page"' : ""} class="nav-item${active ? " active" : ""}${sub ? " sub" : ""}${dim ? " dim" : ""}" data-nav='${esc(
    JSON.stringify(view)
  )}'>${icon || ""}<span class="grow">${esc(label)}</span>${badge || ""}</button>`;
}

const ICON_PAUSED = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M7.5 5.5v9m5-9v9" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>';

/// A manager's sidebar badge: its update count, or a pause mark when it isn't checked.
function mgrBadge(m) {
  if (!isUnchecked(m.id)) return countBadge(cached(m.id, null, "outdated"));
  return `<span class="badge paused" title="Not checked for updates: right-click (or long-press) to include it again">${ICON_PAUSED}</span>`;
}

function countBadge(entry) {
  if (!entry) return "";
  if (entry.status === "loading" && !entry.data?.length) return spinner;
  const n = entry.data?.length || 0;
  return n ? `<span class="badge">${n}</span>` : "";
}

function same(a, b) {
  return a.kind === b.kind && (a.id || null) === (b.id || null) && (a.ws || null) === (b.ws || null);
}

const discoverOn = () => state.snap.settings.catalogsOfficial || state.snap.settings.catalogs.length > 0;

function renderNav() {
  if (!state.snap) return;
  const v = state.view;
  const apps = state.snap.apps;
  const appUpdates = apps.filter((a) => a.updateAvailable).length;
  let total = appUpdates;
  for (const m of checkedManagers()) total += cached(m.id, null, "outdated")?.data?.length || 0;

  const parts = [["apps", appUpdates], ...checkedManagers().map((m) => [m.id, cached(m.id, null, "outdated")?.data?.length || 0])].filter(([, n]) => n > 0);
  const sig = `${total}|${JSON.stringify(parts)}`;
  if (sig !== state.lastCount) {
    state.lastCount = sig;
    invoke("set_update_count", { count: total, parts }).catch(() => {});
  }
  feedSecondScreen(apps);
  const icon = (path) => `<svg viewBox="0 0 20 20" aria-hidden="true">${path}</svg>`;
  let html = `<div class="nav-group">
    ${navItem({
      view: { kind: "updates" },
      label: "Updates",
      icon: icon('<path d="M10 3v10m0-10-4 4m4-4 4 4M4 15.5h12" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>'),
      badge: total ? `<span class="badge">${total}</span>` : "",
      active: v.kind === "updates",
    })}
    ${navItem({
      view: { kind: "apps" },
      label: "Apps from releases",
      icon: icon('<path d="M3.5 6.5 10 3l6.5 3.5v7L10 17l-6.5-3.5v-7Zm0 0L10 10m0 0 6.5-3.5M10 10v7" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>'),
      badge: appUpdates ? `<span class="badge">${appUpdates}</span>` : apps.length ? `<span class="badge quiet">${apps.length}</span>` : "",
      active: v.kind === "apps",
    })}
    ${
      discoverOn()
        ? navItem({
            view: { kind: "discover" },
            label: "Discover",
            icon: icon('<path d="M10 2.8a7.2 7.2 0 1 0 0 14.4 7.2 7.2 0 0 0 0-14.4Zm2.9 4.3-1.6 4.2-4.2 1.6 1.6-4.2 4.2-1.6Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>'),
            badge: "",
            active: v.kind === "discover",
          })
        : ""
    }
    ${phoneOn() ? navItem({
      view: { kind: "phone" },
      label: "On this phone",
      icon: icon('<rect x="5.5" y="2.5" width="9" height="15" rx="2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M9 15h2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>'),
      badge: "",
      active: v.kind === "phone",
    }) : ""}
    ${navItem({
      view: { kind: "launcher" },
      label: "Launcher",
      icon: icon('<rect x="3" y="3" width="5.5" height="5.5" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><rect x="11.5" y="3" width="5.5" height="5.5" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><rect x="3" y="11.5" width="5.5" height="5.5" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><rect x="11.5" y="11.5" width="5.5" height="5.5" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/>'),
      badge: state.snap.settings.launcher.length ? `<span class="badge quiet">${state.snap.settings.launcher.length}</span>` : "",
      active: v.kind === "launcher",
    })}
    ${navItem({
      view: { kind: "history" },
      label: "History",
      icon: icon('<path d="M3.2 10a6.8 6.8 0 1 0 2-4.8M5 2.8v2.9h2.9M10 6.4V10l2.6 1.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>'),
      badge: "",
      active: v.kind === "history",
    })}
  </div>`;

  if (canCleanUp()) {
    html = html.replace(/<\/div>$/, `${navItem({
      view: { kind: "cleanup" },
      label: "Clean up",
      icon: icon('<path d="M4 6h12M8 6V4.2h4V6m-6.6 0 .8 10.2h7.6L14.6 6M8.6 9v4.6M11.4 9v4.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>'),
      badge: "",
      active: v.kind === "cleanup",
    })}</div>`);
  }
  const sys = systemManagers();
  if (sys.length) {
    html += `<div class="nav-group"><div class="nav-label">System</div>`;
    for (const m of sys) {
      html += navItem({
        view: { kind: "manager", id: m.id, tab: "updates" },
        label: m.name,
        icon: glyph(m.id),
        badge: mgrBadge(m),
        active: v.kind === "manager" && v.id === m.id && !v.ws,
      });
    }
    html += `</div>`;
  }
  const mgrs = packageManagers();
  if (mgrs.length) {
    html += `<div class="nav-group"><div class="nav-label">Package managers</div>`;
    for (const m of mgrs) {
      html += navItem({
        view: { kind: "manager", id: m.id },
        label: m.name,
        icon: glyph(m.id),
        badge: mgrBadge(m),
        active: v.kind === "manager" && v.id === m.id && !v.ws,
      });
    }
    html += `</div>`;
  }

  if (!isMobile()) {
    html += `<div class="nav-group"><div class="nav-label">Projects <button id="add-project" title="Add a project folder" aria-label="Add a project folder">+</button></div>`;
    if (!state.snap.workspaces.length) {
      html += `<button class="nav-item dim" id="add-project-2"><span class="grow">Add a project folder…</span></button>`;
    }
    for (const w of state.snap.workspaces) {
      const folder = '<path d="M2.5 5.5a1 1 0 0 1 1-1h4l1.5 1.5h7.5a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1v-9.5Z" fill="none" stroke="currentColor" stroke-width="1.4"/>';
      const single = w.managers.length === 1;
      html += navItem({
        view: { kind: "manager", id: w.managers[0], ws: w.id },
        label: w.name,
        icon: icon(folder),
        badge: single ? countBadge(cached(w.managers[0], w.dir, "outdated")) : "",
        active: single && v.kind === "manager" && v.ws === w.id,
      });
      if (!single) {
        for (const id of w.managers) {
          html += navItem({
            view: { kind: "manager", id, ws: w.id },
            label: mgrMeta(id)?.name || id,
            icon: glyph(id),
            badge: countBadge(cached(id, w.dir, "outdated")),
            active: v.kind === "manager" && v.ws === w.id && v.id === id,
            sub: true,
          });
        }
      }
    }
    html += `</div>`;
  }

  const missing = state.managers.filter((m) => !m.available && m.global);
  if (missing.length && !isMobile()) {
    html += `<div class="nav-group"><div class="nav-label">Not installed</div>`;
    for (const m of missing) {
      html += navItem({ view: { kind: "missing", id: m.id }, label: m.name, icon: glyph(m.id), dim: true, active: v.kind === "missing" && v.id === m.id });
    }
    html += `</div>`;
  }

  if (state.self?.waiting) {
    html += `<button class="self-update" data-self-restart>Pakyard ${esc(state.self.waiting)} is installed<span>Restart →</span></button>`;
  } else if (state.self?.newer) {
    html += `<button class="self-update" data-nav='${esc(JSON.stringify({ kind: "settings" }))}'>Pakyard ${esc(state.self.latest)} is out<span>See what's new →</span></button>`;
  }
  keepFocus($("#nav"), () => ($("#nav").innerHTML = html));
  $("#nav-settings").classList.toggle("active", v.kind === "settings");
  $("#nav-settings").toggleAttribute("aria-current", v.kind === "settings");
  for (const b of $("#nav").querySelectorAll("[data-nav]")) b.onclick = () => go(JSON.parse(b.dataset.nav));
  $("#nav").oncontextmenu = navMenu;
  for (const id of ["add-project", "add-project-2"]) {
    const b = document.getElementById(id);
    if (b) b.onclick = addProject;
  }
}

// ── Right-click menus ───────────────────────────────────────────────────────────────
/// A small menu at the pointer. Items: { label, checked?, danger?, onClick } or "-".
function contextMenu(x, y, items) {
  closeMenu();
  const el = document.createElement("div");
  el.className = "ctx-menu";
  el.setAttribute("role", "menu");
  for (const it of items) {
    if (it === "-") {
      el.insertAdjacentHTML("beforeend", '<div class="ctx-sep"></div>');
      continue;
    }
    const b = document.createElement("button");
    b.className = "ctx-item" + (it.danger ? " danger" : "");
    b.setAttribute("role", it.checked === undefined ? "menuitem" : "menuitemcheckbox");
    if (it.checked !== undefined) b.setAttribute("aria-checked", String(!!it.checked));
    b.innerHTML = `<span class="ctx-check">${it.checked ? "✓" : ""}</span><span>${esc(it.label)}</span>`;
    b.onclick = () => { closeMenu(); it.onClick(); };
    el.appendChild(b);
  }
  document.body.appendChild(el);
  // Keep it on screen.
  const r = el.getBoundingClientRect();
  el.style.left = `${Math.max(6, Math.min(x, innerWidth - r.width - 6))}px`;
  el.style.top = `${Math.max(6, Math.min(y, innerHeight - r.height - 6))}px`;
  el.querySelector("button")?.focus();
  setTimeout(() => {
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", closeMenu);
    window.addEventListener("resize", closeMenu);
  });
}
function outside(e) {
  if (!e.target.closest(".ctx-menu")) closeMenu();
}
function onKey(e) {
  const m = $(".ctx-menu");
  if (!m) return;
  if (e.key === "Escape") { e.preventDefault(); closeMenu(); return; }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const bs = [...m.querySelectorAll("button")];
    const i = bs.indexOf(document.activeElement);
    bs[(i + (e.key === "ArrowDown" ? 1 : bs.length - 1)) % bs.length]?.focus();
  }
}
function closeMenu() {
  $(".ctx-menu")?.remove();
  document.removeEventListener("pointerdown", outside, true);
  document.removeEventListener("keydown", onKey, true);
  window.removeEventListener("blur", closeMenu);
  window.removeEventListener("resize", closeMenu);
}

/// Right-click (or long-press) on a package manager in the sidebar.
function navMenu(e) {
  const b = e.target.closest("[data-nav]");
  if (!b) return;
  const view = JSON.parse(b.dataset.nav);
  if (!["manager", "missing"].includes(view.kind) || view.ws) return;
  const m = mgrMeta(view.id);
  if (!m) return;
  e.preventDefault();
  const items = view.kind === "missing"
    ? [{ label: "Hide from the list", onClick: () => hideManager(m) }]
    : [
        { label: `Open ${m.name}`, onClick: () => go(view) },
        { label: "Check for updates now", onClick: () => { load(m.id, null, "outdated", { force: true }); toast(`Checking ${m.name}…`); } },
        "-",
        { label: "Include in update checks", checked: !isUnchecked(m.id), onClick: () => setChecked(m, isUnchecked(m.id)) },
        { label: "Hide from the sidebar", onClick: () => hideManager(m) },
      ];
  contextMenu(e.clientX, e.clientY, items);
}

/// Hidden: out of the sidebar and every check. Settings → Package managers brings it back.
async function hideManager(m) {
  const s = state.snap.settings;
  if (!s.hiddenManagers.includes(m.id)) s.hiddenManagers.push(m.id);
  await saveSettings();
  if (state.view.id === m.id && ["manager", "missing"].includes(state.view.kind) && !state.view.ws) go({ kind: "updates" });
  renderNav();
  rerender();
  toast(`${m.name} is hidden. Settings → Package managers shows it again.`);
}

/// In or out of Check again, the schedule and the Updates page (it stays in the sidebar).
async function setChecked(m, on) {
  const s = state.snap.settings;
  s.uncheckedManagers = (s.uncheckedManagers || []).filter((x) => x !== m.id);
  if (!on) s.uncheckedManagers.push(m.id);
  await saveSettings();
  if (on) load(m.id, null, "outdated");
  renderNav();
  rerender();
  toast(on ? `${m.name} is checked for updates again` : `${m.name} won't be checked for updates. Its page still checks when you open it.`);
}

function drawer(open) {
  const was = $("#shell").classList.toggle("drawer", open);
  $("#menu-btn").setAttribute("aria-expanded", String(was));
}

function go(view) {
  if (view.kind === "manager" && !view.tab) view.tab = state.view.kind === "updates" ? "updates" : "installed";
  state.view = view;
  state.filter = "";
  try {
    localStorage.setItem("pakyard.view", JSON.stringify(view));
  } catch {}
  drawer(false);
  renderNav();
  render();
  $("#content").scrollTop = 0;
}

// Dual-screen devices: the other display lists what needs updating.
let lastBoard = "";
function feedSecondScreen(apps) {
  if (!isMobile()) return;
  if (!state.snap.settings.secondScreen) {
    if (lastBoard) invoke("second_screen", { json: null }).catch(() => {});
    lastBoard = "";
    return;
  }
  const items = apps
    .filter((a) => a.updateAvailable || (!a.installedVersion && a.latest))
    .map((a) => ({ name: a.name, from: a.installedVersion || "", to: a.latest?.version || "" }));
  const board = JSON.stringify({
    title: "pakyard",
    subtitle: items.length ? `${items.length} ready to install or update` : `${apps.length} apps tracked, nothing new`,
    items,
  });
  if (board === lastBoard) return;
  lastBoard = board;
  invoke("second_screen", { json: board }).catch(() => {});
}

// ── Header ──────────────────────────────────────────────────────────────────────────
function header(title, subtitle, actions = []) {
  $("#title").innerHTML = title;
  $("#subtitle").textContent = subtitle || "";
  const box = $("#top-actions");
  box.innerHTML = "";
  state.pageRefresh = null;
  for (const a of actions) {
    const b = document.createElement("button");
    b.className = "btn " + (a.kind || "");
    b.innerHTML = (a.icon || "") + `<span class="label">${esc(a.label)}</span>`;
    b.title = a.title || a.label;
    b.disabled = !!a.disabled;
    b.onclick = a.onClick;
    // The page's refresh: spins while it runs, and is what pulling the page down does.
    if (a.icon === ICON_REFRESH) {
      const fn = a.onClick;
      state.pageRefresh = fn;
      b.onclick = () => runRefresh(fn);
      if (refreshing.has(viewScope())) {
        b.classList.add("spinning");
        b.disabled = true;
      }
    }
    box.appendChild(b);
  }
}

const refreshing = new Set(); // pages (by viewScope) whose refresh is running

async function runRefresh(fn) {
  const scope = viewScope();
  if (refreshing.has(scope) || !fn) return;
  refreshing.add(scope);
  rerender();
  try {
    await fn();
  } catch (e) {
    toast(String(e), true);
  } finally {
    refreshing.delete(scope);
    rerender();
  }
}

/// Pull the page down from the top to refresh it (touch screens): the page follows the
/// finger, the gap above it says what letting go will do, and it holds open with a spinner
/// while the refresh runs.
const ICON_PULL = '<svg viewBox="0 0 20 20"><path d="M10 4v12m0 0-4.5-4.5M10 16l4.5-4.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const ICON_RELEASE = '<svg viewBox="0 0 20 20"><path d="M10 16V4m0 0L5.5 8.5M10 4l4.5 4.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';
function pullToRefresh() {
  const c = $("#content");
  const ind = document.createElement("div");
  ind.className = "ptr";
  ind.innerHTML = `<span class="ptr-icon">${ICON_PULL}</span><span class="ptr-text">Pull to refresh</span>`;
  c.parentElement.insertBefore(ind, c);
  const FAR = 56; // how far (after the drag's resistance) counts as "let go to refresh"
  const HOLD = 52; // where the page waits while it refreshes
  let y0 = null;
  let pull = 0;
  let shown = "";
  const say = (cls, text) => {
    if (shown === cls) return;
    shown = cls;
    ind.className = `ptr ${cls}`;
    ind.querySelector(".ptr-text").textContent = text;
    // Down while pulling, up once letting go will refresh (swapped, not rotated: Android's
    // WebView doesn't always repaint a rotation mid-drag).
    ind.querySelector(".ptr-icon").innerHTML = cls === "ready" ? ICON_RELEASE : cls === "busy" ? "" : ICON_PULL;
  };
  const place = (px, animate) => {
    c.style.transition = ind.style.transition = animate ? "transform 0.25s ease, height 0.25s ease" : "none";
    c.style.transform = px ? `translateY(${px}px)` : "";
    ind.style.height = `${px}px`;
  };
  ind.style.top = "0px";
  c.addEventListener("touchstart", (e) => {
    y0 = c.scrollTop <= 0 && state.pageRefresh && !$("#modal").open && !refreshing.has(viewScope()) ? e.touches[0].clientY : null;
    pull = 0;
    ind.style.top = `${c.offsetTop}px`;
  }, { passive: true });
  c.addEventListener("touchmove", (e) => {
    if (y0 == null) return;
    const dy = e.touches[0].clientY - y0;
    if (c.scrollTop > 0 || dy < 0) { pull = 0; place(0, false); return; }
    // Resistance: the further it goes, the harder it pulls.
    pull = Math.min(dy * 0.5, FAR * 1.8);
    place(pull, false);
    if (pull >= FAR) say("ready", "Release to refresh");
    else say("", "Pull to refresh");
  }, { passive: true });
  const end = () => {
    if (y0 == null) return;
    y0 = null;
    if (pull < FAR) { place(0, true); return; }
    say("busy", "Checking…");
    place(HOLD, true);
    runRefresh(state.pageRefresh).finally(() => {
      place(0, true);
      setTimeout(() => say("", "Pull to refresh"), 260);
    });
  };
  c.addEventListener("touchend", end);
  c.addEventListener("touchcancel", end);
}

const ICON_REFRESH = '<svg viewBox="0 0 20 20"><path d="M16 10a6 6 0 1 1-1.8-4.3M16 4v3.5h-3.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>';
const ICON_UP = '<svg viewBox="0 0 20 20"><path d="M10 15V5m0 0-4 4m4-4 4 4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';

// ── Selecting several rows ──────────────────────────────────────────────────────────
// Any list of apps or packages can switch to picking: a checkbox on each row, and a bar of
// what can be done to all of them at once. Keys are "app:<id>" or "<manager>|<dir>|<id>",
// so a page mixing managers (Updates) works too.
const selItems = new Map(); // key → { type: "app", a } | { type: "pkg", manager, dir, p, mode, installed }
const viewScope = () => [state.view.kind, state.view.id || "", state.view.ws || "", state.view.tab || ""].join("|");
const selecting = () => state.sel?.scope === viewScope();

/// The checkbox at the start of a row (only while picking); also registers what the row is.
function selBox(key, item) {
  selItems.set(key, item);
  if (!selecting()) return "";
  return `<label class="sel" title="Select"><input type="checkbox" data-sel="${esc(key)}" ${state.sel.keys.has(key) ? "checked" : ""}></label>`;
}

/// "Select" above a list, or while picking: how many, all, none, done.
function selToolbar() {
  if (!selecting()) return `<button class="btn small ghost" data-sel-start>Select</button>`;
  const n = [...state.sel.keys].filter((k) => selItems.has(k)).length;
  return `<span class="meta">${n} selected</span><button class="btn small ghost" data-sel-all>All</button><button class="btn small ghost" data-sel-none>None</button><button class="btn small" data-sel-start>Done</button>`;
}

function chosen() {
  return selecting() ? [...state.sel.keys].map((k) => selItems.get(k)).filter(Boolean) : [];
}

/// What can be done to the selected rows, each with how many it applies to.
function bulkActions(items) {
  const store = state.snap.edition === "store";
  const apps = items.filter((i) => i.type === "app").map((i) => i.a);
  const pkgs = items.filter((i) => i.type === "pkg");
  const can = {
    install: [
      ...apps.filter((a) => !store && !a.options.trackOnly && a.candidates.length && (!a.installedVersion || a.updateAvailable)),
      ...pkgs.filter((i) => i.mode === "search" ? !i.installed : i.mode === "updates" || (i.p.latest && newer(i.p.latest, i.p.version))),
    ],
    mark: apps.filter((a) => a.options.trackOnly && a.latest && (!a.installedVersion || a.updateAvailable)),
    remove: [...apps.filter((a) => a.installedVersion && !a.options.trackOnly && !store), ...pkgs.filter((i) => i.mode !== "search" && !mgrMeta(i.manager)?.system)],
    untrack: apps,
    hold: [...apps.filter((a) => a.installedVersion && !a.held), ...pkgs.filter((i) => i.mode !== "search" && !mgrMeta(i.manager)?.system && !isHeld(i.manager, i.dir, i.p.id))],
    trackOnly: apps.filter((a) => !a.options.trackOnly),
    trackInstall: apps.filter((a) => a.options.trackOnly),
  };
  const anyUpdate = can.install.some((x) => (x.type === "pkg" ? x.mode !== "search" : !!x.installedVersion));
  const anyNew = can.install.some((x) => (x.type === "pkg" ? x.mode === "search" : !x.installedVersion));
  return [
    ["install", anyUpdate && anyNew ? "Install or update" : anyNew ? "Install" : "Update", "primary"],
    ["mark", "Mark as updated", ""],
    ["hold", "Hold", "ghost"],
    ["remove", apps.length && !pkgs.length ? "Uninstall" : "Remove", "danger"],
    ["untrack", "Stop tracking", "danger"],
    ["trackOnly", "Track only", "ghost"],
    ["trackInstall", "Let Pakyard install", "ghost"],
  ]
    .filter(([k]) => can[k].length)
    .map(([k, label, kind]) => ({ k, label: `${label} (${can[k].length})`, kind, items: can[k] }));
}

/// The bar along the bottom while picking.
function selBar() {
  if (!selecting()) return "";
  const items = chosen();
  const acts = bulkActions(items);
  return `<div class="sel-bar"><span><b>${items.length}</b> selected</span><span class="grow"></span>${
    items.length ? acts.map((a) => `<button class="btn small ${a.kind}" data-bulk="${a.k}">${esc(a.label)}</button>`).join("") || '<span class="meta">Nothing to do to all of these</span>' : '<span class="meta">Tick the ones you want</span>'
  }</div>`;
}

const plural = (n, one, many = one + "s") => `${n} ${n === 1 ? one : many}`;
const nameOf = (x) => (x.type === "pkg" ? x.p.name : x.name);
const namesList = (xs) => `<ul class="plain-list">${xs.slice(0, 30).map((x) => `<li>${esc(nameOf(x))}</li>`).join("")}${xs.length > 30 ? `<li>and ${xs.length - 30} more</li>` : ""}</ul>`;

/// "Are you sure?" with the names it applies to listed underneath.
const confirmList = (title, sub, xs, label) =>
  modal({ title, sub, body: namesList(xs), actions: [{ label: "Cancel", value: "cancel", kind: "ghost" }, { label, value: true, kind: "primary" }] }).then((v) => v === true);

async function runBulk(k) {
  const act = bulkActions(chosen()).find((a) => a.k === k);
  if (!act) return;
  const xs = act.items;
  const apps = xs.filter((x) => !x.type);
  const pkgs = xs.filter((x) => x.type === "pkg");
  const done = () => { state.sel = null; renderNav(); rerender(); };
  if (k === "install") {
    done();
    // Packages queue up per manager (and can be cancelled from the activity drawer); apps
    // from releases download one after another.
    for (const i of pkgs) {
      const m = mgrMeta(i.manager);
      const how = i.mode === "search" ? "install" : "upgrade";
      runTask({ manager: i.manager, dir: i.dir, action: how, pkg: i.p, title: `${how === "install" ? "Installing" : "Updating"} ${i.p.name} (${m?.name || i.manager})` });
    }
    for (const a of apps) await installApp(a.id);
  } else if (k === "hold") {
    for (const a of apps) await holdApp(a, { hold: true }, true);
    for (const i of pkgs) await holdPkg(i.manager, i.dir, i.p, null, true);
    toast(`${plural(xs.length, "item")} held: they stay as they are until you let them update again`);
    done();
  } else if (k === "mark") {
    for (const a of apps) await markUpdated(a.id);
    done();
  } else if (k === "remove") {
    // Apps from releases go the way this system removes them; ones Pakyard can't remove
    // itself (Windows Settings, or no known location) are left out and named.
    const plans = await Promise.all(apps.map((a) => invoke("app_uninstall", { id: a.id, confirm: false }).catch(() => ({ how: "none" }))));
    const ok = apps.filter((_, i) => ["trash", "android"].includes(plans[i].how));
    const left = apps.filter((_, i) => !["trash", "android"].includes(plans[i].how));
    const all = [...ok, ...pkgs];
    if (!all.length) return toast("Pakyard can't uninstall these itself: remove them the usual way", true);
    const how = [
      ok.some((a) => plans[apps.indexOf(a)].how === "trash") ? "Apps go to the Trash, where you can put them back." : "",
      ok.some((a) => plans[apps.indexOf(a)].how === "android") ? "Android asks you to confirm each one." : "",
      pkgs.length ? "Packages are removed one at a time by their package manager." : "",
      left.length ? `Left out, as Pakyard can't remove them itself: ${left.map((a) => esc(a.name)).join(", ")}.` : "",
    ].filter(Boolean).join(" ");
    const verb = pkgs.length ? "Remove" : "Uninstall";
    const what = !pkgs.length ? plural(all.length, "app") : !ok.length ? plural(all.length, "package") : plural(all.length, "item");
    if (!(await confirmList(`${verb} ${what}?`, how, all, `${verb} ${all.length}`))) return;
    done();
    for (const i of pkgs) {
      const m = mgrMeta(i.manager);
      runTask({ manager: i.manager, dir: i.dir, action: "uninstall", pkg: i.p, title: `Removing ${i.p.name} (${m?.name || i.manager})` });
    }
    for (const a of ok) {
      try {
        const r = await invoke("app_uninstall", { id: a.id, confirm: true });
        if (r.how === "trash") state.snap.apps = state.snap.apps.filter((x) => x.id !== a.id);
      } catch (e) {
        toast(`${a.name}: ${e}`, true);
      }
    }
    if (ok.length) toast(`Removed ${plural(ok.length, "app")}`);
    renderNav();
    rerender();
    refreshHave?.();
  } else if (k === "untrack") {
    if (!(await confirmList(`Stop tracking ${plural(apps.length, "app")}?`, "They stay installed; Pakyard just stops watching them.", apps, "Stop tracking"))) return;
    for (const a of apps) {
      try {
        await invoke("app_remove", { id: a.id });
        state.snap.apps = state.snap.apps.filter((x) => x.id !== a.id);
      } catch (e) {
        toast(`${a.name}: ${e}`, true);
      }
    }
    done();
  } else if (k === "trackOnly" || k === "trackInstall") {
    for (const a of apps) {
      try {
        replaceApp(await invoke("app_edit", { edit: { id: a.id, options: { ...a.options, trackOnly: k === "trackOnly" } } }));
      } catch (e) {
        toast(`${a.name}: ${e}`, true);
      }
    }
    toast(`${plural(apps.length, "app")} ${k === "trackOnly" ? "set to track only" : "Pakyard can install again"}`);
    done();
  }
}

// ── Holding things at their version ─────────────────────────────────────────────────
// An app or package can stay put (hold), or pass over one version (skip). Held ones leave
// every count and "Update all", and are listed at the end of the Updates page.
const heldAt = (manager, dir, id) => state.snap.settings.held.find((h) => h.manager === manager && h.id === id && (h.dir || "") === (dir || ""));
const isHeld = (manager, dir, id) => !!heldAt(manager, dir, id);

async function holdApp(a, change, quiet = false) {
  try {
    const app = await invoke("app_edit", { edit: { id: a.id, options: { ...a.options, ...change } } });
    replaceApp(app);
    if (!quiet) toast(change.hold ? `${a.name} stays on ${a.installedVersion || "its version"}` : change.skipVersion ? `${a.name} ${change.skipVersion} won't be offered. The next one will.` : `${a.name} updates again`);
  } catch (e) {
    toast(String(e), true);
  }
  renderNav();
  rerender();
}

/// Hold a package: at its version (`version` null), or just past one version. `on` false lets
/// it go.
async function holdPkg(manager, dir, p, version, quiet = false, on = true) {
  const s = state.snap.settings;
  s.held = s.held.filter((h) => h !== heldAt(manager, dir, p.id));
  if (on) s.held.push({ manager, id: p.id, dir: dir || null, version: version || null });
  await saveSettings();
  const e = cached(manager, dir, "outdated");
  if (e?.data) {
    const all = [...e.data, ...(e.held || [])];
    const held = (x) => { const h = heldAt(manager, dir, x.id); return !!h && (!h.version || h.version === x.latest); };
    e.data = all.filter((x) => !held(x));
    e.held = all.filter(held);
  }
  if (!quiet) toast(!on ? `${p.name} updates again` : version ? `${p.name} ${short(version)} won't be offered. The next one will.` : `${p.name} stays on ${short(p.version) || "its version"}`);
  renderNav();
  rerender();
}

/// Right-click (or long-press) on an app or a package, in any list.
document.addEventListener("contextmenu", (e) => {
  const row = e.target.closest?.("#content .row");
  if (!row || e.target.closest("input, .selectable, a")) return;
  const items = row.dataset.app ? appMenu(state.snap.apps.find((a) => a.id === row.dataset.app)) : row.dataset.manager ? pkgMenu(row) : null;
  if (!items?.length) return;
  e.preventDefault();
  contextMenu(e.clientX, e.clientY, items);
});

function appMenu(a) {
  if (!a) return null;
  const items = [{ label: "Details…", onClick: () => appDetails(a.id) }];
  if (a.updateAvailable) items.push("-", { label: `Skip ${a.latest.version}`, onClick: () => holdApp(a, { skipVersion: a.latest.version }) });
  if (a.installedVersion) {
    if (!a.updateAvailable) items.push("-");
    items.push({ label: a.held === "skip" ? `Offer ${a.latest.version} again` : `Hold at ${a.installedVersion}`, checked: a.held === "hold" || undefined, onClick: () => holdApp(a, a.held ? { hold: false, skipVersion: null } : { hold: true }) });
  }
  if (a.backTo) items.push({ label: `Go back to ${a.backTo}…`, onClick: () => goBack(a) });
  if (canPickVersion(a)) items.push({ label: "Install another version…", onClick: () => pickVersion(a) });
  return items;
}

function pkgMenu(row) {
  const { manager, dir } = row.dataset;
  const data = row.querySelector("[data-details]")?.dataset.details;
  if (!data) return null;
  const p = JSON.parse(data);
  const m = mgrMeta(manager);
  const items = [{ label: "Details…", onClick: () => pkgDetails(manager, dir || null, p) }];
  if (m?.system || !p.version) return items;
  items.push("-");
  const h = heldAt(manager, dir, p.id);
  if (h) items.push({ label: h.version ? `Offer ${short(h.version)} again` : "Let it update again", onClick: () => holdPkg(manager, dir || null, p, null, false, false) });
  else {
    if (p.latest && p.latest !== p.version) items.push({ label: `Skip ${short(p.latest)}`, onClick: () => holdPkg(manager, dir || null, p, p.latest) });
    items.push({ label: `Hold at ${short(p.version)}`, onClick: () => holdPkg(manager, dir || null, p, null) });
  }
  return items;
}

/// Everything held that has something newer waiting, at the end of the Updates page.
function heldSection(scopes) {
  const apps = state.snap.apps.filter((a) => a.held && a.latest && a.installedVersion && a.latest.version !== a.installedVersion);
  const pkgs = scopes.flatMap(({ m, dir, label }) => (cached(m.id, dir, "outdated")?.held || []).map((p) => ({ m, dir, label, p })));
  if (!apps.length && !pkgs.length) return "";
  const row = (name, meta, from, to, attrs) => `<div class="row held-row"><div><div class="name">${esc(name)}</div><div class="meta">${esc(meta)}</div></div>${verCell(from, to, true)}<div class="actions"><button class="btn small ghost" ${attrs}>${attrs.startsWith("data-why") ? "Why?" : "Let it update"}</button></div></div>`;
  return `<details class="section held"${state.heldOpen ? " open" : ""}><summary>Held <span class="count">${apps.length + pkgs.length}</span><span class="meta">not updated until you say so</span></summary><div class="list">${
    apps.map((a) => row(a.name, a.held === "skip" ? "This version is skipped" : "Held at its version", a.installedVersion, a.latest.version, `data-unhold-app="${esc(a.id)}"`)).join("")
  }${pkgs.map(({ m, dir, label, p }) => row(p.name, p.security?.malicious ? `${label} · The newest version is reported as malicious` : `${label} · ${heldAt(m.id, dir, p.id)?.version ? "This version is skipped" : "Held at its version"}`, p.version, p.latest, p.security?.malicious ? `data-why='${esc(JSON.stringify({ manager: m.id, dir, p }))}'` : `data-unhold='${esc(JSON.stringify({ manager: m.id, dir, p }))}'`)).join("")}</div></details>`;
}
document.addEventListener("click", (e) => {
  const b = e.target.closest?.("[data-unhold-app],[data-unhold],[data-why]");
  if (!b) return;
  if (b.dataset.why) {
    const { manager, dir, p } = JSON.parse(b.dataset.why);
    return pkgDetails(manager, dir, p);
  }
  if (b.dataset.unholdApp) {
    const a = state.snap.apps.find((x) => x.id === b.dataset.unholdApp);
    if (a) holdApp(a, { hold: false, skipVersion: null });
  } else {
    const { manager, dir, p } = JSON.parse(b.dataset.unhold);
    holdPkg(manager, dir, p, null, false, false);
  }
});
document.addEventListener("toggle", (e) => { if (e.target.matches?.("details.held")) state.heldOpen = e.target.open; }, true);

// ── Going back to an earlier version ────────────────────────────────────────────────
const canPickVersion = (a) => state.snap.edition !== "store" && !a.options.trackOnly && !!a.latest && !!a.candidates.length;

/// Put back the copy the last update replaced.
async function goBack(a) {
  if (!(await confirmBox(`Go back to ${a.name} ${a.backTo}?`, `Pakyard kept the copy that ${esc(a.installedVersion || "the update")} replaced, and puts it back. ${esc(a.latest?.version || "The update")} won't be offered again; the one after it will. If ${esc(a.name)} is open, quit it first.`, "Go back"))) return;
  try {
    replaceApp(await invoke("app_go_back", { id: a.id }));
    toast(`${a.name} is ${a.backTo} again`);
  } catch (e) {
    toast(`${a.name}: ${e}`, true);
  }
  renderNav();
  rerender();
}

/// "v1.2" and "1.2" are the same version: Android reports it without the v.
const bare = (v) => String(v || "").replace(/^v(?=\d)/i, "");

/// Any release that installs here, older ones included.
async function pickVersion(a) {
  const asked = modal({
    title: `${a.name}: other versions`,
    sub: isMobile()
      ? "Android only goes back to an older version once the newer one is uninstalled, which deletes its data. Pakyard won't offer the newest again until there's one after it."
      : "An older version may not read data a newer one has saved. Pakyard won't offer the newest again until there's one after it.",
    body: `<div id="pv-list" class="loading">${spinner} Looking up its releases…</div>`,
    actions: [{ label: "Cancel", value: null, kind: "ghost" }, { label: "Install", kind: "primary", value: (d) => $('input[name="ver"]:checked', d)?.value || null }],
  });
  invoke("app_versions", { id: a.id })
    .then((list) => {
      const el = $("#pv-list");
      if (!el) return;
      el.className = "asset-pick";
      el.innerHTML = list.length
        ? list.map((v) => ({ ...v, mine: bare(v.version) === bare(a.installedVersion) })).map((v) => `<label><input type="radio" name="ver" value="${esc(v.version)}" ${v.mine ? "disabled" : ""}><span>${esc(v.version)}${v.prerelease ? ' <span class="tag">pre-release</span>' : ""}${v.mine ? ' <span class="tag good">installed</span>' : ""}<br><small>${esc(v.file)}</small></span><small>${esc(v.date || "")}</small></label>`).join("")
        : "<p>No release has a download for this device.</p>";
    })
    .catch((e) => { const el = $("#pv-list"); if (el) el.outerHTML = `<div class="notice bad selectable">${esc(String(e))}</div>`; });
  const v = await asked;
  if (!v || typeof v !== "string") return;
  if (isMobile() && newer(a.installedVersion, v) && !(await confirmBox(`Go back to ${a.name} ${v}?`, `Android has to uninstall ${esc(a.name)} ${esc(a.installedVersion)} first, and that deletes its data on this device: settings, sign-ins and anything not saved elsewhere. Pakyard downloads the older version before it asks.`, "Uninstall and go back"))) return;
  installApp(a.id, null, v);
}

// One set of handlers for every page's checkboxes and bars.
document.addEventListener("click", (e) => {
  const t = e.target.closest("[data-sel-start],[data-sel-all],[data-sel-none],[data-bulk]");
  if (!t) return;
  if (t.matches("[data-sel-start]")) state.sel = selecting() ? null : { scope: viewScope(), keys: new Set() };
  else if (t.matches("[data-sel-all]")) state.sel.keys = new Set(selItems.keys());
  else if (t.matches("[data-sel-none]")) state.sel.keys.clear();
  else return void runBulk(t.dataset.bulk);
  rerender();
});
document.addEventListener("change", (e) => {
  const t = e.target;
  if (!t.matches?.("[data-sel]") || !state.sel) return;
  if (t.checked) state.sel.keys.add(t.dataset.sel);
  else state.sel.keys.delete(t.dataset.sel);
  rerender();
});

// ── Rendering ───────────────────────────────────────────────────────────────────────
let renderQueued = false;
function rerender() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(() => {
    renderQueued = false;
    render(true);
  });
}

function render(soft = false) {
  if (!state.snap) return;
  // Keep focus and caret in the filter/search box across re-renders.
  const focused = document.activeElement?.id;
  const caret = document.activeElement?.selectionStart;
  // Background refreshes re-render the page: keep anything half-typed.
  const typed = new Map();
  if (soft) {
    for (const el of $("#content").querySelectorAll("input[id], textarea[id], select[id]")) {
      typed.set(el.id, el.type === "checkbox" ? el.checked : el.value);
    }
  }
  const v = state.view;
  selItems.clear();
  if (state.sel && state.sel.scope !== viewScope()) state.sel = null;
  keepFocus($("#content"), () => page(v, soft));
  for (const [id, val] of typed) {
    const el = document.getElementById(id);
    if (!el) continue;
    if (el.type === "checkbox") el.checked = val;
    else el.value = val;
  }
  if (focused) {
    const el = document.getElementById(focused);
    if (el && el !== document.activeElement) {
      el.focus();
      if (caret != null && el.setSelectionRange) el.setSelectionRange(caret, caret);
    }
  }
}

function page(v, soft) {
  if (v.kind === "updates") renderUpdates();
  else if (v.kind === "apps") renderApps();
  else if (v.kind === "manager") renderManager();
  else if (v.kind === "missing") renderMissing();
  else if (v.kind === "settings") renderSettings(soft);
  else if (v.kind === "discover") renderDiscover();
  else if (v.kind === "launcher") renderLauncher();
  else if (v.kind === "phone") renderPhone();
  else if (v.kind === "history") renderHistory();
  else if (v.kind === "cleanup") renderCleanup();
}

const SEVERITY = { critical: 4, high: 3, moderate: 2, medium: 2, low: 1 };
const urgency = (p) => (!p.security ? -1 : p.security.malicious ? 9 : SEVERITY[p.security.severity] || 0);

/// What a security check found: the update fixes something, or shouldn't be installed.
function securityTag(p) {
  const s = p.security;
  if (!s) return "";
  if (s.malicious) return `<span class="tag bad" title="The newest version is reported as malicious: don't install it">malicious version</span>`;
  const word = SEVERITY[s.severity] >= 3 ? `security fix: ${s.severity}` : "security fix";
  return `<span class="tag ${SEVERITY[s.severity] >= 3 ? "bad" : "warn"}" title="${esc(plural(s.fixes.length, "known vulnerability", "known vulnerabilities"))} fixed by this update">${word}</span>`;
}

function securityNote(p) {
  const s = p.security;
  if (!s) return "";
  const link = (v) => `<a href="#" data-href="https://osv.dev/vulnerability/${encodeURIComponent(v.id)}">${esc(v.id)}</a>`;
  return `${s.malicious ? `<div class="notice bad"><b>Don't install the newest version.</b> <span>It's reported as malicious on osv.dev.</span></div>` : ""}${
    s.fixes.length ? `<h4>This update fixes</h4><ul class="vulns">${s.fixes.slice(0, 12).map((v) => `<li>${v.severity ? `<span class="tag ${SEVERITY[v.severity] >= 3 ? "bad" : "warn"}">${esc(v.severity)}</span> ` : ""}<span translate="no">${esc(v.summary || "")}</span> ${link(v)}</li>`).join("")}</ul>${s.fixes.length > 12 ? `<p class="meta">and ${s.fixes.length - 12} more</p>` : ""}` : ""
  }`;
}

function pkgRow(p, { manager, dir, mode, installedIds }) {
  const meta = [p.name !== p.id ? p.id : "", p.description].filter(Boolean).join(" · ");
  const kindTag = p.kind && !["formula"].includes(p.kind) ? `<span class="tag${p.kind === "cask" ? " accent" : ""}">${esc(p.kind)}</span>` : "";
  let actions = "";
  const data = esc(JSON.stringify(p));
  const working = busy(manager, dir, p.id);
  const f = mode !== "search" && working && following(manager, dir);
  if (f) {
    const n = tail(p.id);
    actions = f.done.has(n) ? '<span class="tag good">updated</span>'
      : f.failed.has(n) ? '<span class="tag bad">failed</span>'
      : f.current === n ? `<span class="tag">updating</span><button class="btn small" disabled>${spinner}</button>`
      : '<span class="tag">waiting</span>';
  } else if (working && isQueued(manager, dir, p.id)) {
    actions = `<span class="tag">queued</span><button class="btn small ghost" data-unqueue='${esc(JSON.stringify({ manager, dir, id: p.id }))}'>Cancel</button>`;
  } else if (working) {
    actions = `<button class="btn small" disabled title="Running: see the activity drawer">${spinner}</button>`;
  } else if (mode === "search") {
    actions = installedIds?.has(p.id)
      ? '<span class="tag good">installed</span>'
      : `<button class="btn small primary" data-act="install" data-pkg='${data}'>Install</button>`;
  } else {
    const up = mode === "updates" || (p.latest && newer(p.latest, p.version));
    if (up) actions += `<button class="btn small primary" data-act="upgrade" data-pkg='${data}'>Update</button>`;
    if (mode !== "updates" && !mgrMeta(manager)?.system) actions += `<button class="btn small ghost danger" data-act="uninstall" data-pkg='${data}'>Remove</button>`;
  }
  const box = selBox(`${manager}|${dir || ""}|${p.id}`, { type: "pkg", manager, dir, p, mode, installed: !!installedIds?.has(p.id) });
  return `<div class="row${box ? " picking" : ""}" data-manager="${esc(manager)}" data-dir="${esc(dir || "")}">${box}
    <div class="pkg-open" data-details='${data}' title="Details and what's changed"><div class="name">${esc(p.name)}${kindTag}${securityTag(p)}</div>${meta ? `<div class="meta">${esc(meta)}</div>` : ""}</div>
    <span class="pkg-open" data-details='${data}' title="What's changed">${verCell(p.version, p.latest, mode !== "search")}</span>
    <div class="actions">${actions}</div>
  </div>`;
}

function wirePkgActions(root) {
  for (const b of root.querySelectorAll("[data-unqueue]")) {
    b.onclick = () => {
      const { manager, dir, id } = JSON.parse(b.dataset.unqueue);
      for (const [tid, q] of queued) if (q.rk === runKey(manager, dir, id)) cancelTask(tid);
    };
  }
  for (const el of root.querySelectorAll("[data-details]")) {
    el.onclick = () => {
      const row = el.closest(".row");
      pkgDetails(row.dataset.manager, row.dataset.dir || null, JSON.parse(el.dataset.details));
    };
  }
  for (const b of root.querySelectorAll("[data-act]")) {
    b.onclick = async () => {
      const row = b.closest(".row");
      const manager = row.dataset.manager;
      const dir = row.dataset.dir || null;
      const pkg = JSON.parse(b.dataset.pkg);
      const act = b.dataset.act;
      const m = mgrMeta(manager);
      if (act === "uninstall" && !(await confirmBox(`Remove ${pkg.name}?`, `${esc(m?.name || manager)} will uninstall it${dir ? ` from ${esc(dir)}` : ""}.`))) return;
      b.disabled = true;
      b.innerHTML = spinner;
      const verb = { install: "Installing", uninstall: "Removing", upgrade: "Updating" }[act];
      await runTask({ manager, dir, action: act, pkg, title: `${verb} ${pkg.name} (${m?.name || manager})` });
    };
  }
}

// A package's details: what's changed since the installed version, and where it lives.
async function pkgDetails(manager, dir, p) {
  const m = mgrMeta(manager);
  const up = p.latest && p.latest !== p.version && !p.security?.malicious;
  const ver = up ? `${esc(short(p.version) || "–")} → <b>${esc(short(p.latest))}</b>` : esc(short(p.version || p.latest || ""));
  const shown = modal({
    title: p.name,
    sub: `${esc(m?.name || manager)}${p.name !== p.id ? ` · <code>${esc(p.id)}</code>` : ""}${ver ? ` · ${ver}` : ""}`,
    body: `<div id="pd" class="loading">${spinner} Looking up what's changed…</div>`,
    actions: [
      ...(up ? [{ label: "Update", value: "upgrade", kind: "primary" }] : []),
      ...(p.version && !m?.system ? [{ label: "Remove", value: "uninstall", kind: "ghost danger" }] : []),
      ...(p.version && !m?.system ? (isHeld(manager, dir, p.id) ? [{ label: "Let it update again", value: "unhold", kind: "ghost" }] : [...(up ? [{ label: "Skip this version", value: "skip", kind: "ghost" }] : []), { label: "Hold", value: "hold", kind: "ghost" }]) : []),
      { label: "Close", value: "close", kind: up ? "ghost" : "primary" },
    ],
  });
  invoke("pm_details", { manager, package: p })
    .then((d) => {
      const el = $("#pd");
      if (!el) return;
      el.className = "pkg-details";
      const L = d.links;
      const link = (label, url) => (url ? `<a href="#" data-href="${esc(url)}">${label}</a>` : "");
      const links = [link("Homepage", L.homepage), link("Source", L.repository), link(manager === "brew" && /Homebrew\/homebrew-/.test(L.changelog || "") ? "Homebrew history" : "Changelog", L.changelog)].filter(Boolean).join(" · ");
      let html = securityNote(p);
      // 9.1 → 9.1_1: Homebrew rebuilt the same version (a new dependency, a packaging fix).
      const base = (v) => String(v || "").split(",")[0].replace(/_\d+$/, "");
      if (manager === "brew" && up && base(p.version) === base(p.latest)) html += `<p class="notice">Same ${esc(p.name)} ${esc(base(p.latest))}, rebuilt by Homebrew (usually because something it depends on changed).</p>`;
      if (L.description || p.description) html += `<p class="pd-desc">${esc(L.description || p.description)}</p>`;
      if (links) html += `<p class="pd-links">${links}</p>`;
      if (d.releases.length) {
        html += `<h4>${d.newer ? `What's new since ${esc(short(p.version))}` : "Recent releases"}</h4>`;
        html += d.releases
          .map((r) => `<h5 class="rn-head">${esc(r.version)}${r.title && r.title !== r.version && !r.title.endsWith(r.version) ? ` <small class="pd-title">${esc(r.title)}</small>` : ""}<small>${esc(r.date || "")}</small></h5><div class="md selectable">${r.notes.trim() ? md(r.notes) : "<p>No notes for this one.</p>"}</div>`)
          .join("");
      } else if (L.notes) {
        html += `<h4>Release notes</h4><div class="md selectable">${md(L.notes)}</div>`;
      } else {
        html += `<p class="meta">${d.error ? esc(d.error) : `${esc(m?.name || manager)} doesn't link to release notes for this package.`}${L.changelog || L.repository ? " Try the links above." : ""}</p>`;
      }
      el.innerHTML = html;
      for (const a of el.querySelectorAll("a[data-href]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.dataset.href }); };
      for (const a of el.querySelectorAll("a[data-ext]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.href }); };
    })
    .catch((e) => {
      const el = $("#pd");
      if (el) el.outerHTML = `<div class="notice bad selectable">${esc(String(e))}</div>`;
    });
  const v = await shown;
  if (v === "hold" || v === "skip" || v === "unhold") return holdPkg(manager, dir, p, v === "skip" ? p.latest : null, false, v !== "unhold");
  if (v === "upgrade" || v === "uninstall") {
    if (v === "uninstall" && !(await confirmBox(`Remove ${p.name}?`, `${esc(m?.name || manager)} will uninstall it${dir ? ` from ${esc(dir)}` : ""}.`))) return;
    const verb = v === "upgrade" ? "Updating" : "Removing";
    await runTask({ manager, dir, action: v, pkg: p, title: `${verb} ${p.name} (${m?.name || manager})` });
  }
}

function listBlock(entry, rows, emptyMsg) {
  if (!entry || (entry.status === "loading" && !entry.data.length)) return `<div class="list"><div class="loading">${spinner} Asking the package manager…</div></div>`;
  if (entry.status === "error") return `<div class="notice bad selectable">${esc(entry.error)}</div>`;
  if (!rows.length) return `<div class="empty"><p>${esc(emptyMsg)}</p></div>`;
  return `<div class="list">${rows.join("")}</div>`;
}

// ── Updates (everything) ────────────────────────────────────────────────────────────
function renderUpdates() {
  const apps = state.snap.apps.filter((a) => a.updateAvailable);
  const mgrs = checkedManagers();
  let anyLoading = false;
  let total = apps.length;
  let html = "";

  if (apps.length) {
    html += `<div class="section"><div class="section-head"><h2>Apps from releases <span class="count">${apps.length}</span></h2>
      <button class="btn small" id="update-all-apps">Update all</button></div>
      <div class="list">${apps.map(appRow).join("")}</div></div>`;
  }
  const scopes = [...mgrs.map((m) => ({ m, dir: null, label: m.name }))];
  for (const w of state.snap.workspaces) for (const id of w.managers) {
    const m = mgrMeta(id);
    if (m?.available) scopes.push({ m, dir: w.dir, label: `${w.name} · ${m.name}` });
  }
  for (const { m, dir, label } of scopes) {
    const e = cached(m.id, dir, "outdated");
    if (!e) load(m.id, dir, "outdated");
    if (!e || e.status === "loading") anyLoading = true;
    const n = e?.data?.length || 0;
    total += n;
    if (e?.status === "error") {
      html += `<div class="section"><div class="section-head"><h2>${glyph(m.id)} ${esc(label)}</h2></div><div class="notice bad selectable">${esc(e.error)}</div></div>`;
      continue;
    }
    if (!n) continue;
    html += `<div class="section"><div class="section-head"><h2>${glyph(m.id)} ${esc(label)} <span class="count">${n}</span></h2>
      <button class="btn small" data-upall="${esc(m.id)}" data-dir="${esc(dir || "")}"${busy(m.id, dir) ? " disabled" : ""}>${busy(m.id, dir) ? `${spinner} Updating…` : "Update all"}</button></div>
      <div class="list">${e.data.map((p) => pkgRow(p, { manager: m.id, dir, mode: "updates" })).join("")}</div></div>`;
  }
  if (anyLoading) {
    const waiting = scopes.filter(({ m, dir }) => cached(m.id, dir, "outdated")?.status !== "ok" && cached(m.id, dir, "outdated")?.status !== "error");
    html += `<div class="loading">${spinner} Checking ${esc(waiting.map((s) => s.label).join(", "))}…</div>`;
  }
  const heldHtml = heldSection(scopes);
  if (!html) {
    html = `<div class="empty"><img src="mark.svg" alt=""><h3>All caught up</h3><p>${
      state.snap.apps.length || mgrs.length
        ? "Every app and package Pakyard watches is on its newest version."
        : "Add an app from its GitHub, GitLab or Codeberg releases to start tracking it."
    }</p>${state.snap.apps.length ? "" : `<button class="btn primary" id="go-apps">Add an app</button>`}
    <p class="iokig-line">Pakyard is free, from <a href="#" data-href="https://iokig.com">iokig</a>. <a href="#" data-href="https://ko-fi.com/slastrina">Buy us a coffee</a> if it helps.</p></div>`;
  }
  if (state.self?.waiting) html = `<div class="notice restart-note"><span>Pakyard ${esc(state.self.waiting)} is installed. Restart to use it.</span><button class="btn small primary" data-self-restart>Restart</button></div>` + html;
  html += heldHtml;
  const paused = visibleManagers().filter((m) => isUnchecked(m.id));
  if (paused.length && html) {
    html += `<p class="meta paused-note">${ICON_PAUSED} Not checked for updates: ${paused.map((m) => esc(m.name)).join(", ")}. ${isMobile() ? "Long-press" : "Right-click"} one in the sidebar, or use Settings → Package managers, to include it again.</p>`;
  }
  if (selItems.size) html = `<div class="toolbar sel-tools">${selToolbar()}</div>` + html + selBar();
  const pending = scopes
    .map((sc) => ({ ...sc, pkgs: cached(sc.m.id, sc.dir, "outdated")?.data || [] }))
    .filter((sc) => sc.pkgs.length);
  header("Updates", anyLoading ? "Checking…" : total ? `${total} update${total === 1 ? "" : "s"} waiting` : "Everything is current", [
    { label: "Check again", icon: ICON_REFRESH, onClick: refreshEverything },
    ...(total
      ? [{ label: state.updatingAll ? "Updating…" : "Update all", icon: ICON_UP, kind: "primary", disabled: !!state.updatingAll, onClick: () => updateEverything(apps, pending) }]
      : []),
  ]);
  const c = $("#content");
  c.innerHTML = html;
  wirePkgActions(c);
  wireAppRows(c);
  $("#go-apps", c)?.addEventListener("click", () => go({ kind: "apps" }));
  for (const a of c.querySelectorAll("[data-href]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.dataset.href }); };
  $("#update-all-apps", c)?.addEventListener("click", async () => {
    for (const a of apps) await installApp(a.id);
  });
  for (const b of c.querySelectorAll("[data-upall]")) {
    b.onclick = () => {
      const m = mgrMeta(b.dataset.upall);
      updateAll(m, b.dataset.dir || null, m.name);
    };
  }
}

/// Every update on the Updates page, one after another: apps from releases, then each
/// package manager and project, then system updates last (they may ask for an admin password
/// or want a restart). One at a time so package managers don't fight over their locks.
async function updateEverything(apps, pending) {
  const installable = state.snap.edition === "store" ? [] : apps.filter((a) => a.candidates.length && !a.options.trackOnly);
  // A new release of the whole system is its own decision, not one of many updates.
  const release = pending.filter((p) => p.m.id === "ubuntu");
  pending = pending.filter((p) => p.m.id !== "ubuntu");
  const system = pending.filter((p) => p.m.system);
  const packages = pending.filter((p) => !p.m.system);
  const lines = [
    installable.length ? `<li>${installable.length} app${installable.length === 1 ? "" : "s"} from releases</li>` : "",
    ...packages.map((p) => `<li>${p.pkgs.length} from ${esc(p.label)}</li>`),
    ...system.map((p) => `<li>${p.pkgs.length} ${esc(p.label)}${p.pkgs.some((x) => /restart/.test(x.description || "")) ? " (some need a restart)" : ""}</li>`),
  ].join("");
  const ok = await modal({
    title: "Update everything?",
    sub: "Pakyard runs these one after another. Follow along in the activity drawer.",
    body: `<ul class="notes" style="margin:0;padding-left:18px">${lines}</ul>${
      system.length ? `<p class="meta" style="margin-top:12px">System updates may ask for your password and will wait for a restart rather than restart on their own.</p>` : ""
    }${release.length ? `<p class="meta" style="margin-top:12px">Left out: the new Ubuntu release. Start that one from its own row.</p>` : ""}`,
    actions: [{ label: "Cancel", value: false, kind: "ghost" }, { label: "Update all", value: true, kind: "primary" }],
  });
  if (ok !== true) return;
  state.updatingAll = true;
  rerender();
  try {
    for (const a of installable) await installApp(a.id);
    // Queue every package manager's updates up front (each manager runs its own one at a
    // time, and anything waiting can be cancelled), then system updates once they're done.
    await Promise.all(packages.map((p) => updateAll(p.m, p.dir, p.label)));
    for (const p of system) await updateAll(p.m, p.dir, p.label);
    toast("Everything Pakyard could update is done");
  } finally {
    state.updatingAll = false;
    refreshEverything();
  }
}

async function refreshEverything() {
  // Installed lists too, so something removed outside Pakyard drops off.
  for (const k of [...state.cache.keys()]) if (k.endsWith("|outdated") || k.endsWith("|list")) state.cache.delete(k);
  rerender();
  const managers = Promise.all(checkedManagers().map((m) => load(m.id, null, "outdated")));
  try {
    const apps = await invoke("apps_check", { ids: null });
    state.snap.apps = apps;
  } catch (e) {
    toast(String(e), true);
  }
  renderNav();
  rerender();
  await managers;
}

// ── Apps from releases ──────────────────────────────────────────────────────────────
function hostLabel(repo) {
  if (repo.kind === "fdroid") return repo.host === "f-droid.org" ? "F-Droid" : "IzzyOnDroid";
  return repo.kind === "github" ? "GitHub" : repo.kind === "gitlab" ? "GitLab" : repo.host;
}

function avatar(app) {
  const owner = app.repo.path.split("/")[0];
  const letter = esc(app.name.slice(0, 1).toUpperCase());
  if (app.repo.kind === "github") {
    return `<div class="avatar" data-letter="${letter}"><img src="https://github.com/${encodeURIComponent(owner)}.png?size=80" alt=""></div>`;
  }
  return `<div class="avatar">${letter}</div>`;
}

/// A newer release that has nothing for this device, unless that one is installed anyway.
const aheadOf = (a) => (a.ahead && a.installedVersion !== a.ahead && !newer(a.installedVersion, a.ahead) ? a.ahead : null);

function appRow(a) {
  const prog = state.progress.get(a.id);
  const latest = a.latest?.version;
  let status = `${esc(a.repo.path)} · ${esc(hostLabel(a.repo))}${a.installedVersion ? "" : " · not installed"}`;
  if (a.lastError) status = `<span class="error-text">${esc(a.lastError)}</span>`;
  else if (!a.latest) status += " · no releases yet";
  else if (a.options.trackOnly) status += ` · <span class="tag">track only</span>`;
  else if (a.held) status += ` · <span class="tag" title="Not updated until you say so">${a.held === "skip" ? `skipping ${esc(a.latest.version)}` : "held"}</span>`;
  else if (a.options.autoUpdate) status += ` · <span class="tag" title="Installs its updates by itself">auto</span>`;
  else if (!a.candidates.length) status += ` · <span class="error-text">no download for this device</span>`;
  const ahead = !a.lastError && a.latest && aheadOf(a) ? `<div class="meta ahead" title="This is the newest version with a download for this device">${esc(aheadOf(a))} isn't out for this device yet</div>` : "";
  let action;
  if (prog) {
    const pct = prog.total ? Math.round((prog.received / prog.total) * 100) : 0;
    action = `<div><div class="meta">${prog.stage === "download" ? `Downloading ${pct ? pct + "%" : ""}` : "Installing…"}</div>
      <div role="progressbar" aria-valuemin="0" aria-valuemax="100"${pct ? ` aria-valuenow="${pct}"` : ""} aria-label="${esc(a.name)}" class="progress${prog.stage !== "download" || !pct ? " indeterminate" : ""}"><i style="width:${pct}%"></i></div></div>`;
  } else if (a.options.trackOnly) {
    action = a.latest && (!a.installedVersion || a.updateAvailable)
      ? `<button class="btn small" data-app-mark="${esc(a.id)}" title="Record ${esc(a.latest.version)} as the version you have">Mark as updated</button>`
      : "";
  } else if (a.candidates.length && !newer(a.installedVersion, latest)) {
    const store = state.snap.edition === "store";
    const label = store ? "Download" : !a.installedVersion ? "Install" : a.updateAvailable ? "Update" : "Reinstall";
    action = `<button class="btn small ${label === "Reinstall" ? "ghost" : "primary"}" data-app-install="${esc(a.id)}">${label}</button>`;
  } else action = "";
  const box = selBox(`app:${a.id}`, { type: "app", a });
  return `<div class="row app-row${box ? " picking" : ""}" data-app="${esc(a.id)}">${box}
    ${avatar(a)}
    <div style="min-width:0"><div class="name">${esc(a.name)}${a.latest?.prerelease ? '<span class="tag">pre-release</span>' : ""}</div><div class="meta">${status}</div>${ahead}</div>
    ${verCell(a.installedVersion, latest, !!a.installedVersion && a.updateAvailable)}
    <div class="actions">${action}<button class="icon-btn" data-app-more="${esc(a.id)}" aria-label="Details for ${esc(a.name)}">
      <svg viewBox="0 0 20 20"><circle cx="5" cy="10" r="1.4" fill="currentColor"/><circle cx="10" cy="10" r="1.4" fill="currentColor"/><circle cx="15" cy="10" r="1.4" fill="currentColor"/></svg></button></div>
  </div>`;
}

function wireAppRows(root) {
  for (const img of root.querySelectorAll(".avatar img")) {
    img.onerror = () => img.replaceWith(document.createTextNode(img.parentElement?.dataset.letter || ""));
  }
  for (const b of root.querySelectorAll("[data-app-install]")) b.onclick = () => installApp(b.dataset.appInstall);
  for (const b of root.querySelectorAll("[data-app-more]")) b.onclick = () => appDetails(b.dataset.appMore);
  for (const b of root.querySelectorAll("[data-app-mark]")) b.onclick = () => markUpdated(b.dataset.appMark);
}

async function installApp(id, asset = null, version = null) {
  const a = state.snap.apps.find((x) => x.id === id);
  if (!a || installing.has(id)) return;
  installing.add(id);
  try {
    await installAppOnce(a, id, asset, version);
  } finally {
    installing.delete(id);
  }
}

const installing = new Set();

async function installAppOnce(a, id, asset, version) {
  if (state.snap.edition === "store") {
    // Store builds open the download; "I've installed it" records the version.
    try {
      await invoke("app_install", { id, asset });
      const ok = await modal({
        title: `Downloading ${a.name} ${a.latest?.version || ""}`,
        sub: "Open the file to install it. Pakyard will compare future releases with this version.",
        actions: [{ label: "Not yet", value: false, kind: "ghost" }, { label: "I've installed it", value: true, kind: "primary" }],
      });
      if (ok) replaceApp(await invoke("app_edit", { edit: { id, installedVersion: a.latest?.version || "" } }));
      renderNav();
      rerender();
    } catch (e) {
      toast(String(e), true);
    }
    return;
  }
  taskFor(`app:${id}`, `${a.installedVersion && !version ? "Updating" : "Installing"} ${a.name}${version ? ` ${version}` : ""}`);
  state.progress.set(id, { stage: "download", received: 0, total: 0 });
  rerender();
  try {
    const updated = await invoke("app_install", { id, asset, version });
    replaceApp(updated);
    toast(`${a.name} ${updated.installedVersion || ""} is ready${!version && aheadOf(updated) ? `. ${aheadOf(updated)} isn't out for this device yet` : ""}`);
  } catch (e) {
    toast(`${a.name}: ${e}`, true);
  }
  state.progress.delete(id);
  renderNav();
  rerender();
}

async function markUpdated(id) {
  const a = state.snap.apps.find((x) => x.id === id);
  if (!a?.latest) return;
  try {
    replaceApp(await invoke("app_edit", { edit: { id, installedVersion: a.latest.version } }));
    toast(`${a.name} marked as ${a.latest.version}`);
  } catch (e) {
    toast(String(e), true);
  }
  renderNav();
  rerender();
}

function replaceApp(updated) {
  const i = state.snap.apps.findIndex((x) => x.id === updated.id);
  if (i >= 0) state.snap.apps[i] = updated;
  else state.snap.apps.push(updated);
}

function renderApps() {
  const apps = [...state.snap.apps].sort((a, b) => (b.updateAvailable - a.updateAvailable) || a.name.localeCompare(b.name));
  header("Apps from releases", `${apps.length} tracked · GitHub, GitLab, Codeberg${isMobile() ? " and F-Droid" : ""}`, [
    { label: "Import…", kind: "ghost", title: "Import apps to track, from a link or a file", onClick: importTracked },
    { label: "Check now", icon: ICON_REFRESH, onClick: refreshEverything },
  ]);
  const p = state.preview;
  let html = `<form class="add-box" id="add-form">
      <input class="field" id="add-url" placeholder="Paste a repository link: github.com/owner/app, gitlab.com/group/app, codeberg.org/owner/app" autocomplete="off" spellcheck="false">
      <button class="btn primary" type="submit" ${state.previewBusy ? "disabled" : ""}>${state.previewBusy ? spinner : ""}Look up</button>
    </form>`;
  if (p) {
    const best = p.candidates[0];
    html += `<div class="preview">
      <h3>${esc(p.repo.path)}</h3>
      <div class="meta">${esc(hostLabel(p.repo))} · ${p.releaseCount} release${p.releaseCount === 1 ? "" : "s"}${
        p.latest ? ` · ${p.ahead ? "newest for this device" : "newest"} <b>${esc(p.latest.version)}</b>${p.latest.publishedAt ? ` on ${esc(p.latest.publishedAt.slice(0, 10))}` : ""}` : ""
      }</div>
      ${
        p.alreadyTracked
          ? '<p class="error-text">Already in your yard.</p>'
          : !p.latest
            ? '<p class="error-text">No releases yet: Pakyard will watch for the first one.</p>'
            : best
              ? `<p class="meta">Pakyard would install <code>${esc(best.name)}</code>${best.size ? ` (${size(best.size)})` : ""}${
                  p.candidates.length > 1 ? `, one of ${p.candidates.length} that fit this device` : ""
                }.${p.ahead ? ` <span>${esc(p.ahead)} isn't out for this device yet.</span>` : ""}</p>`
              : `<p class="error-text">No recent release has a download for this device. Set a file filter below if the name is unusual.</p>`
      }
      <div class="grid">
        <label class="stack">Name<input class="field" id="pv-name" value="${esc(p.name)}"></label>
        <label class="stack">Version you already have (optional)<input class="field" id="pv-installed" placeholder="leave blank if none"></label>
        <label class="stack">File filter (regular expression, optional)<input class="field" id="pv-filter" placeholder="e.g. arm64.*\\.dmg$" spellcheck="false"></label>
      </div>
      <div class="toolbar" style="margin:0;gap:18px">
        <label class="check"><input type="checkbox" id="pv-pre"> Include pre-releases</label>
        <label class="check"><input type="checkbox" id="pv-track" ${best ? "" : "checked"}> Track only: notify me, don't install</label>
      </div>
      <div class="toolbar" style="margin:14px 0 0">
        <button class="btn primary" id="pv-add" ${p.alreadyTracked ? "disabled" : ""}>Track</button>
        <button class="btn" id="pv-add-install" ${p.alreadyTracked || !best ? "disabled" : ""}>Track and install</button>
        <button class="btn ghost" id="pv-cancel">Cancel</button>
      </div>
    </div>`;
  }
  if (!apps.length && !p) {
    html += `<div class="empty"><img src="mark.svg" alt=""><h3>Your yard is empty</h3>
      <p>Paste the link to any project that publishes releases. Pakyard picks the right download for this ${esc(
        state.snap.platform.os === "android" ? "phone" : "computer"
      )}, installs it, and tells you when there's a new version.</p>
      <button class="btn" id="import-btn">Import a list…</button></div>`;
  } else if (apps.length) {
    const rows = apps.map(appRow).join("");
    html += `<div class="toolbar sel-tools">${selToolbar()}</div><div class="list">${rows}</div>${selBar()}`;
  }
  const c = $("#content");
  const typed = $("#add-url")?.value || "";
  c.innerHTML = html;
  $("#add-url").value = typed;
  wireAppRows(c);
  $("#add-form").onsubmit = async (e) => {
    e.preventDefault();
    const url = $("#add-url").value.trim();
    if (!url) return;
    state.previewBusy = true;
    rerender();
    try {
      state.preview = await invoke("app_preview", { url, prereleases: false });
      state.preview.url = url;
    } catch (err) {
      toast(String(err), true);
    }
    state.previewBusy = false;
    rerender();
  };
  $("#import-btn", c)?.addEventListener("click", importTracked);
  if (p) {
    $("#pv-pre").onchange = async (e) => {
      try {
        const keep = state.preview.url;
        state.preview = await invoke("app_preview", { url: keep, prereleases: e.target.checked });
        state.preview.url = keep;
        rerender();
        setTimeout(() => ($("#pv-pre").checked = e.target.checked));
      } catch (err) {
        toast(String(err), true);
      }
    };
    $("#pv-cancel").onclick = () => {
      state.preview = null;
      rerender();
    };
    const add = async (andInstall) => {
      try {
        const app = await invoke("app_add", {
          app: {
            url: state.preview.url,
            name: $("#pv-name").value,
            installedVersion: $("#pv-installed").value || null,
            options: { prereleases: $("#pv-pre").checked, assetFilter: $("#pv-filter").value || null, androidPackage: null, trackOnly: $("#pv-track").checked },
          },
        });
        replaceApp(app);
        state.preview = null;
        $("#add-url").value = "";
        renderNav();
        rerender();
        toast(`Tracking ${app.name}`);
        if (andInstall && !app.options.trackOnly) installApp(app.id);
      } catch (err) {
        toast(String(err), true);
      }
    };
    $("#pv-add").onclick = () => add(false);
    $("#pv-add-install").onclick = () => add(true);
  }
}

async function appDetails(id) {
  const a = state.snap.apps.find((x) => x.id === id);
  if (!a) return;
  const r = a.latest;
  const cands = a.candidates;
  const body = `
    ${aheadOf(a) ? `<div class="notice" style="margin-bottom:14px">${esc(aheadOf(a))} isn't out for this device yet, so Pakyard offers ${esc(r.version)}.</div>` : ""}
    ${a.backTo || canPickVersion(a) ? `<div class="toolbar">${canPickVersion(a) ? '<button type="button" class="btn small" id="d-versions">Install another version…</button>' : ""}${a.backTo ? `<button type="button" class="btn small" id="d-back">Go back to ${esc(a.backTo)}…</button>` : ""}</div>` : ""}
    <div class="form-grid">
      <label>Name<input class="field" id="d-name" value="${esc(a.name)}"></label>
      <label>Installed version (blank if not installed)<input class="field" id="d-installed" value="${esc(a.installedVersion || "")}"></label>
      <label>File filter (regular expression)<input class="field" id="d-filter" value="${esc(a.options.assetFilter || "")}" spellcheck="false"></label>
      ${isMobile() ? `<label>Android package<input class="field" id="d-pkg" value="${esc(a.options.androidPackage || "")}" placeholder="read from the APK on install"></label>` : ""}
      <label class="check"><input type="checkbox" id="d-pre" ${a.options.prereleases ? "checked" : ""}> Include pre-releases</label>
      <label class="check"><input type="checkbox" id="d-track" ${a.options.trackOnly ? "checked" : ""}> Track only: notify me, don't install</label>
      <label class="check"><input type="checkbox" id="d-hold" ${a.held ? "checked" : ""}> ${a.held === "skip" ? `Skip ${esc(a.latest.version)}` : `Hold${a.installedVersion ? ` at ${esc(a.installedVersion)}` : ""}: don't offer updates`}</label>
      ${a.canAuto ? `<label class="check" title="After a background check, while the app is closed. It must be signed by the same developer as the copy you have."><input type="checkbox" id="d-auto" ${a.options.autoUpdate ? "checked" : ""}> Install updates by itself</label>` : ""}
    </div>
    ${
      cands.length > 1
        ? `<h4 style="margin:18px 0 8px">Downloads that fit this device</h4><div class="asset-pick">${cands
            .map(
              (c, i) => `<label><input type="radio" name="asset" value="${esc(c.name)}" ${i === 0 ? "checked" : ""}>${esc(c.name)}<small>${size(c.size)}</small></label>`
            )
            .join("")}</div>`
        : ""
    }
    ${r ? `<h4 style="margin:18px 0 6px">${esc(r.title)} <span class="tag">${esc(r.version)}</span></h4><div class="notes selectable">${esc(r.notes || "No release notes.").slice(0, 6000)}</div>` : ""}`;
  // How it would be uninstalled here (none when Pakyard doesn't know where it went).
  const plan = a.options.trackOnly || state.snap.edition === "store" ? { how: "none" } : await invoke("app_uninstall", { id, confirm: false }).catch(() => ({ how: "none" }));
  const choice = await modal({
    title: a.name,
    sub: `${esc(a.repo.path)} · checked ${ago(a.lastChecked)}${a.installedPath ? ` · ${esc(a.installedPath)}` : ""}`,
    body,
    onOpen: (d, finish) => {
      if ($("#d-back", d)) $("#d-back", d).onclick = () => finish("back");
      if ($("#d-versions", d)) $("#d-versions", d).onclick = () => finish("versions");
    },
    actions: [
      ...(plan.how !== "none" ? [{ label: "Uninstall…", value: "uninstall", kind: "ghost danger" }] : []),
      { label: "Stop tracking", value: "remove", kind: "ghost danger" },
      { label: "Open page", value: "open", kind: "ghost" },
      ...(a.installedPath && !isMobile() ? [{ label: "Show", value: "reveal", kind: "ghost" }] : []),
      ...(cands.length && !a.options.trackOnly ? [{ label: "Install selected", value: (d) => "install:" + ($('input[name="asset"]:checked', d)?.value || ""), kind: "" }] : []),
      {
        label: "Save",
        kind: "primary",
        value: (d) => ({
          name: $("#d-name", d).value,
          installedVersion: $("#d-installed", d).value,
          options: {
            prereleases: $("#d-pre", d).checked,
            assetFilter: $("#d-filter", d).value || null,
            androidPackage: $("#d-pkg", d)?.value || a.options.androidPackage || null,
            trackOnly: $("#d-track", d).checked,
            hold: a.held === "skip" ? false : $("#d-hold", d).checked,
            skipVersion: a.held === "skip" && $("#d-hold", d).checked ? a.options.skipVersion : null,
            autoUpdate: $("#d-auto", d)?.checked ?? a.options.autoUpdate,
          },
        }),
      },
    ],
  });
  if (!choice) return;
  if (choice === "uninstall") {
    await uninstallTracked(a, plan);
  } else if (choice === "remove") {
    const how = plan.how === "none" ? " Pakyard doesn't know where it's installed, so remove it the usual way." : " To remove it as well, use Uninstall instead.";
    if (await confirmBox(`Stop tracking ${a.name}?`, `The app stays installed; Pakyard just stops watching it.${how}`, "Stop tracking")) {
      await invoke("app_remove", { id });
      state.snap.apps = state.snap.apps.filter((x) => x.id !== id);
      renderNav();
      rerender();
    }
  } else if (choice === "open") {
    invoke("open_url", { url: r?.htmlUrl || `https://${a.repo.host}/${a.repo.path}` }).catch((e) => toast(String(e), true));
  } else if (choice === "back") {
    goBack(a);
  } else if (choice === "versions") {
    pickVersion(a);
  } else if (choice === "reveal") {
    invoke("app_reveal", { id }).catch((e) => toast(String(e), true));
  } else if (typeof choice === "string" && choice.startsWith("install:")) {
    installApp(id, choice.slice(8) || null);
  } else if (typeof choice === "object") {
    try {
      replaceApp(await invoke("app_edit", { edit: { id, ...choice } }));
      renderNav();
      rerender();
    } catch (e) {
      toast(String(e), true);
    }
  }
}

/// Uninstall an app from releases the way this system does it (`plan` from app_uninstall).
/// Returns true once it's gone (or handed to the system to finish).
async function uninstallTracked(a, plan) {
  const id = a.id;
  plan = plan || (await invoke("app_uninstall", { id, confirm: false }).catch(() => ({ how: "none" })));
  const what = {
    trash: [`Uninstall ${a.name}?`, `Pakyard moves <code>${esc(plan.path || "")}</code> to the Trash and stops tracking it. You can put it back from the Trash.`, "Move to Trash"],
    settings: [`Uninstall ${a.name}?`, "Windows removes apps from Settings → Apps: Pakyard opens it there. Stop tracking it here once it's gone.", "Open Settings"],
    android: [`Uninstall ${a.name}?`, "Android asks you to confirm. Afterwards it shows here as not installed; Stop tracking takes it off the list.", "Uninstall"],
  }[plan.how];
  if (!what) {
    toast(`Pakyard doesn't know where ${a.name} is installed: remove it the usual way`, true);
    return false;
  }
  if (!(await confirmBox(...what))) return false;
  try {
    const done = await invoke("app_uninstall", { id, confirm: true });
    if (done.how === "trash") {
      state.snap.apps = state.snap.apps.filter((x) => x.id !== id);
      toast(`${a.name} is in the Trash`);
    }
    renderNav();
    rerender();
    refreshHave?.();
    return true;
  } catch (e) {
    toast(String(e), true);
    return false;
  }
}

// ── One package manager (global or in a project) ────────────────────────────────────
/// Which copy Pakyard runs (pip runs as `python3 -m pip`, so that's the Python), and any
/// others further along PATH that it doesn't.
function whichLine(m) {
  const what = m.id === "pip" ? "pip runs with" : "Using";
  const others = m.others || [];
  const use = (path) => `<button class="link" data-use-program='${esc(JSON.stringify({ program: m.program, path }))}'>Use this one</button>`;
  return `<div class="which"><span>${what} <code>${esc(m.path)}</code>${
    m.picked ? ` <span class="tag">picked</span> <button class="link" data-use-program='${esc(JSON.stringify({ program: m.program, path: null }))}'>Use the first on PATH</button>` : ""
  }</span>${
    others.length
      ? `<details><summary>${others.length} other cop${others.length === 1 ? "y" : "ies"} on PATH, not used</summary>${others.map((o) => `<div class="which-other"><code>${esc(o)}</code>${use(o)}</div>`).join("")}</details>`
      : ""
  }</div>`;
}

/// Pick which copy of a program Pakyard runs (Homebrew's gem over macOS's own, say).
async function useProgram({ program, path }) {
  const paths = { ...(state.snap.settings.programPaths || {}) };
  if (path) paths[program] = path;
  else delete paths[program];
  state.snap.settings.programPaths = paths;
  await saveSettings();
  state.managers = await invoke("managers_detect");
  for (const m of state.managers) if (m.program === program) invalidate(m.id, null);
  toast(path ? `Pakyard now runs ${path}` : `Pakyard runs the first ${program} on your PATH again`);
  renderNav();
  rerender();
}
document.addEventListener("click", (e) => {
  const b = e.target.closest?.("[data-use-program]");
  if (b) useProgram(JSON.parse(b.dataset.useProgram));
});

function renderManager() {
  const v = state.view;
  const m = mgrMeta(v.id);
  const ws = v.ws ? workspace(v.ws) : null;
  const dir = ws?.dir || null;
  if (!m) return;

  const installed = cached(m.id, dir, "list");
  const outdated = cached(m.id, dir, "outdated");
  if (!installed) load(m.id, dir, "list");
  if (!outdated) load(m.id, dir, "outdated");

  const tabs = [
    ["installed", "Installed", installed?.data?.length ? `<span class="badge quiet">${installed.data.length}</span>` : ""],
    ["updates", "Updates", outdated?.data?.length ? `<span class="badge">${outdated.data.length}</span>` : outdated?.status === "loading" ? spinner : ""],
    ...(m.search ? [["search", ws ? "Add packages" : "Search", ""]] : []),
    ...(hasSources(m, ws) ? [["sources", m.sources[0].toUpperCase() + m.sources.slice(1), ""]] : []),
  ];
  if (m.system) tabs[0][1] = "Installed";

  const sub = ws ? `${ws.dir}` : `${m.version || m.name} · ${m.blurb}`;
  const where = !ws && m.path ? whichLine(m) : "";
  const actions = [{ label: "Refresh", icon: ICON_REFRESH, onClick: async () => { invalidate(m.id, dir); renderNav(); await Promise.all([load(m.id, dir, "list"), load(m.id, dir, "outdated")]); } }];
  if (m.refresh && !ws) actions.unshift({ label: "Update index", title: `Fetch the newest package lists (${m.name})`, kind: "ghost", onClick: () => runTask({ manager: m.id, dir: null, action: "refresh", title: `Updating ${m.name}'s package index` }) });
  if (outdated?.data?.length) actions.push({ label: busy(m.id, dir) ? "Updating…" : "Update all", icon: ICON_UP, kind: "primary", disabled: busy(m.id, dir), onClick: () => updateAll(m, dir, `${m.name}${ws ? ` in ${ws.name}` : ""}`) });
  if (ws) actions.push({ label: "Remove project", kind: "ghost", onClick: () => removeProject(ws) });
  if (m.system && m.id !== "msstore") actions.splice(1, 0, { label: "Open system settings", kind: "ghost", onClick: () => invoke("open_system_updates").catch((e) => toast(String(e), true)) });
  header(`${glyph(m.id)} ${esc(ws ? `${ws.name} · ${m.name}` : m.name)}`, sub, actions);

  let html = where + `<div class="tabs" role="tablist">${tabs
    .map(([id, label, badge]) => `<button role="tab" aria-selected="${v.tab === id}" class="tab${v.tab === id ? " active" : ""}" data-tab="${id}">${label}${badge}</button>`)
    .join("")}</div>`;

  if (v.tab === "installed") {
    const f = state.filter.toLowerCase();
    const outMap = new Map((outdated?.data || []).map((p) => [p.id, p.latest]));
    let rows = (installed?.data || []).map((p) => ({ ...p, latest: outMap.get(p.id) || null }));
    const deps = rows.filter((p) => p.kind === "dependency").length;
    const showDeps = state.showDeps;
    if (!showDeps) rows = rows.filter((p) => p.kind !== "dependency");
    if (f) rows = rows.filter((p) => `${p.id} ${p.name} ${p.description || ""}`.toLowerCase().includes(f));
    const shown = rows.slice(0, 400);
    const list = listBlock(installed, shown.map((p) => pkgRow(p, { manager: m.id, dir, mode: "installed" })), f ? "Nothing matches that filter." : "Nothing installed yet.");
    html += `<div class="toolbar"><input class="field" id="filter" placeholder="Filter ${installed?.data?.length || ""} packages" value="${esc(state.filter)}" autocomplete="off" spellcheck="false">
      ${deps ? `<label class="check"><input type="checkbox" id="show-deps" ${showDeps ? "checked" : ""}> Show ${deps} dependencies</label>` : ""}${shown.length ? `<span class="grow"></span>${selToolbar()}` : ""}</div>`;
    html += list + selBar();
    if (rows.length > shown.length) html += `<p class="meta" style="margin-top:10px">Showing the first ${shown.length} of ${rows.length}: filter to find the rest.</p>`;
  } else if (v.tab === "sources") {
    html += sourcesTab(m, dir);
  } else if (v.tab === "updates") {
    const list = listBlock(outdated, (outdated?.data || []).map((p) => pkgRow(p, { manager: m.id, dir, mode: "updates" })), "Everything here is on its newest version.");
    if (outdated?.data?.length) html += `<div class="toolbar sel-tools">${selToolbar()}</div>`;
    html += list + heldSection([{ m, dir, label: m.name }].filter(() => outdated?.held?.length)) + selBar();
  } else {
    const q = state.search.trim();
    const res = q ? cached(m.id, dir, "search", q) : null;
    const installedIds = new Set((installed?.data || []).map((p) => p.id));
    html += `<form class="toolbar" id="search-form"><input class="field" id="search" placeholder="Search ${esc(m.name)}${
      ["pip", "pipx", "poetry", "uv"].includes(m.id) ? " (exact PyPI name)" : ""
    }" value="${esc(state.search)}" autocomplete="off" spellcheck="false"><button class="btn primary">Search</button></form>`;
    if (q && res) {
      const list = listBlock(res, res.data.map((p) => pkgRow(p, { manager: m.id, dir, mode: "search", installedIds })), `No results for “${q}”.`);
      if (res.data?.length) html += `<div class="toolbar sel-tools">${selToolbar()}</div>`;
      html += list + selBar();
    }
  }
  const c = $("#content");
  c.innerHTML = html;
  for (const b of c.querySelectorAll("[data-tab]")) b.onclick = () => { state.view.tab = b.dataset.tab; render(); };
  const filter = $("#filter", c);
  if (filter) filter.oninput = (e) => { state.filter = e.target.value; rerender(); };
  const deps = $("#show-deps", c);
  if (deps) deps.onchange = (e) => { state.showDeps = e.target.checked; rerender(); };
  const sf = $("#search-form", c);
  if (sf) {
    sf.onsubmit = (e) => {
      e.preventDefault();
      state.search = $("#search", c).value;
      if (state.search.trim()) load(m.id, dir, "search", { query: state.search.trim(), force: true });
    };
    if (!state.search) $("#search", c).focus();
  }
  wirePkgActions(c);
  wireSources(c, m, dir);
}

// ── Sources: taps, repositories, buckets, remotes, registries ───────────────────────
// Poetry's sources belong to a project, so they show only inside one.
const hasSources = (m, ws) => !!m.sources && !m.system && (m.id !== "poetry" || !!ws);

function sourcesTab(m, dir) {
  const e = cached(m.id, dir, "sources") || (load(m.id, dir, "sources"), null);
  const rows = (e?.data || []).map((x) => {
    const working = busy(m.id, dir, `source:${x.name}`);
    const url = x.url && x.url !== x.name ? x.url : "";
    return `<div class="row">
      <div><div class="name selectable">${esc(x.name)}</div>${url ? `<div class="meta selectable">${esc(url)}</div>` : ""}</div>
      <span></span>
      <div class="actions">${working ? `<button class="btn small" disabled>${spinner}</button>` : `<button class="btn small ghost danger" data-src-rm="${esc(x.name)}">Remove</button>`}</div>
    </div>`;
  });
  const word = { repositories: "repository", registries: "registry", "package indexes": "index" }[m.sources] || m.sources.replace(/s$/, "");
  return `<div class="toolbar"><p class="meta" style="flex:1">Where ${esc(m.name)} gets packages from${m.sourceExample.startsWith("pls") ? `, like <code>${esc(m.sourceExample.replace(/^pls source add\s*/, "").split(" --")[0])}</code>` : ""}.</p>
      <button class="btn primary" id="src-add">Add ${esc(word)}</button></div>
    ${listBlock(e, rows, `No ${m.sources} added.`)}`;
}

function wireSources(c, m, dir) {
  const add = $("#src-add", c);
  if (!add) return;
  add.onclick = async () => {
    const ex = m.sourceExample.replace(/^pls source add\s*/, "");
    const v = await modal({
      title: `Add to ${m.name}'s ${m.sources}`,
      sub: `For example: <code>${esc(ex)}</code>`,
      body: `<div class="form-grid">
        <label>Name<input class="field" id="src-name" spellcheck="false" autocomplete="off" placeholder="${esc(ex.split(" ")[0])}"></label>
        <label>Link (when it needs one)<input class="field" id="src-url" spellcheck="false" autocomplete="off" placeholder="https://…"></label></div>`,
      actions: [
        { label: "Cancel", value: "cancel", kind: "ghost" },
        { label: "Add", kind: "primary", value: (d) => ({ name: $("#src-name", d).value.trim(), url: $("#src-url", d).value.trim() || null }) },
      ],
    });
    if (!v || v === "cancel" || !v.name) return;
    await runTask({ manager: m.id, dir, action: "addsource", source: v, title: `Adding ${v.name} to ${m.name}` });
    invalidateSources(m.id, dir);
  };
  for (const b of c.querySelectorAll("[data-src-rm]")) {
    b.onclick = async () => {
      const name = b.dataset.srcRm;
      if (!(await confirmBox(`Remove ${name}?`, `${esc(m.name)} stops getting packages from it. Anything already installed from it stays.`))) return;
      await runTask({ manager: m.id, dir, action: "removesource", source: { name, url: null }, title: `Removing ${name} from ${m.name}` });
      invalidateSources(m.id, dir);
    };
  }
}

function invalidateSources(id, dir) {
  state.cache.delete(key(id, dir, "sources"));
  rerender();
}

// Package managers Pakyard can install for you, with one you already have:
// [the manager to use, its package, Homebrew kind].
const BOOTSTRAP = {
  mas: [["brew", "mas", "formula"]],
  pipx: [["brew", "pipx", "formula"], ["apt", "pipx"], ["dnf", "pipx"], ["scoop", "pipx"], ["pip", "pipx"]],
  uv: [["brew", "uv", "formula"], ["winget", "astral-sh.uv"], ["scoop", "uv"], ["pipx", "uv"], ["pip", "uv"]],
  poetry: [["pipx", "poetry"], ["brew", "poetry", "formula"]],
  pnpm: [["brew", "pnpm", "formula"], ["winget", "pnpm.pnpm"], ["npm", "pnpm"]],
  yarn: [["brew", "yarn", "formula"], ["npm", "yarn"]],
  npm: [["brew", "node", "formula"], ["winget", "OpenJS.NodeJS.LTS"], ["dnf", "nodejs"], ["zypper", "nodejs-default"], ["apt", "npm"]],
  pip: [["brew", "python", "formula"], ["winget", "Python.Python.3.13"], ["apt", "python3-pip"], ["dnf", "python3-pip"], ["zypper", "python3-pip"]],
  cargo: [["brew", "rustup", "formula"], ["winget", "Rustlang.Rustup"]],
  gem: [["brew", "ruby", "formula"], ["winget", "RubyInstallerTeam.Ruby.3.4"]],
  flatpak: [["apt", "flatpak"], ["dnf", "flatpak"], ["zypper", "flatpak"], ["pacman", "flatpak"]],
  snap: [["apt", "snapd"], ["dnf", "snapd"]],
  fwupd: [["apt", "fwupd"], ["dnf", "fwupd"], ["zypper", "fwupd"]],
  scoop: [],
};

/// The way to install manager `id` here, if Pakyard has one: { via, pkg }.
function bootstrapFor(id) {
  for (const [via, pid, kind] of BOOTSTRAP[id] || []) {
    const m = mgrMeta(via);
    if (m?.available) return { via: m, pkg: { id: pid, name: pid, version: null, latest: null, description: null, kind: kind || null } };
  }
  return null;
}

async function installManager(id) {
  const target = mgrMeta(id);
  const b = bootstrapFor(id);
  if (!b) return invoke("open_url", { url: target.homepage });
  await runTask({ manager: b.via.id, dir: null, action: "install", pkg: b.pkg, title: `Installing ${target.name} with ${b.via.name}` });
  state.managers = await invoke("managers_detect");
  renderNav();
  if (mgrMeta(id)?.available) {
    toast(`${target.name} is ready`);
    go({ kind: "manager", id, tab: "installed" });
  } else render();
  refreshHave();
}

function renderMissing() {
  const m = mgrMeta(state.view.id);
  const b = bootstrapFor(m.id);
  header(`${glyph(m.id)} ${esc(m.name)}`, "Not installed on this computer");
  $("#content").innerHTML = `<div class="empty"><h3>${esc(m.name)} isn't installed</h3>
    <p>${esc(m.blurb)}. ${b ? `Pakyard can install it for you with ${esc(b.via.name)} (<code>${esc(b.pkg.id)}</code>), or you` : "Pakyard looks for <code>" + esc(m.program) + "</code> on your PATH;"} ${b ? "can get it yourself." : "install it and it shows up here."}</p>
    ${b ? `<button class="btn primary" id="boot" ${busy(b.via.id, null, b.pkg.id) ? "disabled" : ""}>${busy(b.via.id, null, b.pkg.id) ? spinner : `Install with ${esc(b.via.name)}`}</button>` : ""}
    <button class="btn ${b ? "" : "primary"}" id="get">${b ? "Website" : `Get ${esc(m.name)}`}</button>
    <button class="btn ghost" id="hide">Hide from the list</button></div>`;
  $("#boot")?.addEventListener("click", () => installManager(m.id));
  $("#get").onclick = () => invoke("open_url", { url: m.homepage });
  $("#hide").onclick = async () => {
    state.snap.settings.hiddenManagers.push(m.id);
    state.managers = state.managers.filter((x) => x.id !== m.id || x.available);
    await saveSettings();
    go({ kind: "updates" });
  };
}

// ── Rattleboard ─────────────────────────────────────────────────────────────────────
/// macOS: what Pakyard may do with other apps, for Settings and the welcome. Only the Finder
/// one can be looked up.
function macPermRows(finder) {
  const f = {
    granted: `<span class="tag good">allowed</span>`,
    denied: `<button class="btn small" type="button" data-perm-open="finder">Open System Settings</button>`,
  }[finder] || `<button class="btn small" type="button" data-perm-ask>Allow</button>`;
  return [
    ["Move apps to the Trash", finder === "denied" ? "It's turned off. Switch on Finder under Pakyard in System Settings." : "Pakyard asks Finder to do it, App Store apps included. macOS asks you once.", f],
    ["Change other apps", "Needed to update or replace some apps. macOS doesn't show Pakyard whether it's on: look for Pakyard under App Management.", `<button class="btn small" type="button" data-perm-open="apps">Open System Settings</button>`],
  ];
}

function wireMacPerms(root, again) {
  const ask = root.querySelector("[data-perm-ask]");
  if (ask) ask.onclick = async () => {
    ask.disabled = true;
    const st = await invoke("mac_permission", { ask: true }).catch((e) => (toast(String(e), true), "unknown"));
    if (st === "unknown") toast("macOS didn't answer: make sure Finder is running, then try again", true);
    again();
  };
  for (const b of root.querySelectorAll("[data-perm-open]")) b.onclick = () => {
    invoke("mac_permission_open", { which: b.dataset.permOpen }).catch((e) => toast(String(e), true));
    // Back from System Settings: show what changed.
    window.addEventListener("focus", again, { once: true });
  };
}

async function loadMacPerms() {
  const st = await invoke("mac_permission", { ask: false }).catch(() => null);
  const box = $("#perm-box");
  if (!box || !st) return;
  box.hidden = false;
  $("#perm-rows").innerHTML = macPermRows(st).map(([name, about, act]) => `<div class="set"><div>${name}<p>${about}</p></div><div>${act}</div></div>`).join("");
  wireMacPerms(box, loadMacPerms);
}

async function loadRattleboard() {
  const box = $("#rb-box");
  const sub = $("#rb-sub");
  if (!box) return;
  const s = state.snap.settings;
  const b = s.rattleboard || { mode: "off" };
  const st = await invoke("rattleboard_status").catch(() => null);
  const when = st ? new Date(st.at).toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" }) : "";
  const line = st ? `<p class="meta rb-status${/^Couldn/.test(st.text) ? " bad" : ""}">${esc(st.text)} at ${esc(when)}</p>` : "";
  if (b.mode === "local" || b.mode === "network") {
    const where = b.mode === "local" ? "this computer" : b.url.replace(/^https?:\/\//, "");
    sub.innerHTML = `Connected to <b>${esc(b.name)}</b>${b.name === "This computer" ? "" : ` on ${esc(where)}`}.`;
    box.innerHTML = `<div class="toolbar" style="margin:0"><button class="btn small" id="rb-test">Send a test</button><button class="btn small ghost" id="rb-off">Disconnect</button></div>${line}`;
    $("#rb-test").onclick = async (e) => {
      e.target.disabled = true;
      try {
        await invoke("rattleboard_test");
        toast("Sent to the board");
      } catch (err) {
        toast(String(err), true);
      }
      loadRattleboard();
    };
    $("#rb-off").onclick = async () => {
      await invoke("rattleboard_disconnect");
      s.rattleboard = { mode: "off", url: "", name: "", key: null };
      s.notifyTo = "desktop";
      renderSettings(false);
    };
    return;
  }
  const d = isMobile() ? { installed: false, running: false } : await invoke("rattleboard_detect").catch(() => ({ installed: false, running: false }));
  sub.innerHTML = d.running
    ? "Rattleboard is running on this computer."
    : d.installed
      ? "Rattleboard is installed here, but not running: open it, then use it."
      : `Not connected. ${isMobile() ? "Pair a board on your network." : "Use a board on your network, or <a href=\"#\" data-href=\"https://iokig.com/rattleboard\">get Rattleboard</a>."}`;
  box.innerHTML = `${d.installed ? `<button class="btn small primary" id="rb-local">Use this computer's Rattleboard</button>` : ""}
    <div class="token-row"><input class="field" id="rb-link" placeholder="rattleboard://pair?…" spellcheck="false" autocomplete="off"><button class="btn small" id="rb-net">Connect</button></div>
    <p class="meta" style="margin:4px 0 0">A pair link comes from the board's Rattleboard → Settings → API server → Copy link.</p>${line}`;
  for (const a of $("#settings-form").querySelectorAll("#rb-sub a[data-href]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.dataset.href }); };
  const connect = async (mode, btn) => {
    const v = $("#rb-link").value.trim();
    const args = { mode, link: null, url: null, key: null };
    if (mode === "network" && !v.startsWith("rattleboard://")) return toast("Paste the board's pair link (it starts with rattleboard://pair); it carries the board's key", true);
    if (v.startsWith("rattleboard://")) args.link = v;
    btn.disabled = true;
    btn.innerHTML = spinner;
    try {
      s.rattleboard = await invoke("rattleboard_connect", args);
      if ((s.notifyTo || "desktop") === "desktop") s.notifyTo = "both";
      toast(`Connected to ${s.rattleboard.name}`);
      renderSettings(false);
    } catch (e) {
      toast(String(e), true);
      btn.disabled = false;
      btn.textContent = mode === "local" ? "Use this computer's Rattleboard" : "Connect";
    }
  };
  $("#rb-local")?.addEventListener("click", (e) => connect("local", e.target));
  $("#rb-net").onclick = (e) => connect("network", e.target);
}

// ── Projects ────────────────────────────────────────────────────────────────────────
async function addProject() {
  let dir;
  try {
    dir = await dialog.open({ directory: true, multiple: false, title: "Choose a project folder" });
  } catch (e) {
    return toast(String(e), true);
  }
  if (!dir) return;
  try {
    const ws = await invoke("workspace_add", { dir, managers: null });
    if (!state.snap.workspaces.find((w) => w.id === ws.id)) state.snap.workspaces.push(ws);
    const missing = ws.managers.filter((id) => !mgrMeta(id)?.available);
    if (missing.length) toast(`${ws.name} uses ${missing.join(", ")}, which isn't installed`, true);
    go({ kind: "manager", id: ws.managers[0], ws: ws.id, tab: "installed" });
  } catch (e) {
    toast(String(e), true);
  }
}

async function removeProject(ws) {
  if (!(await confirmBox(`Remove ${ws.name} from Pakyard?`, "The folder and its packages stay as they are.", "Remove"))) return;
  await invoke("workspace_remove", { id: ws.id });
  state.snap.workspaces = state.snap.workspaces.filter((w) => w.id !== ws.id);
  go({ kind: "updates" });
}

// ── Settings ────────────────────────────────────────────────────────────────────────
// Every page edits the same settings object, so a save never strands an older copy: only
// what the backend owns (the last update check) comes back from it.
/// A fresh snapshot from the backend, keeping the settings object the pages hold.
function adoptSnapshot(snap) {
  const s = state.snap?.settings;
  if (s) {
    for (const k of Object.keys(s)) if (!(k in snap.settings)) delete s[k];
    Object.assign(s, snap.settings);
    snap.settings = s;
  }
  state.snap = snap;
}

/// Settings → Access tokens: which login Pakyard uses for GitHub (a pasted token, the GitHub
/// CLI's, or none) and how much of the hour's allowance is left.
async function showGithubStatus() {
  const el = $("#gh-status");
  if (!el) return;
  let st;
  try {
    st = await invoke("github_status");
  } catch {
    el.textContent = "";
    return;
  }
  if (!el.isConnected) return;
  if (!st) { el.remove(); return; }
  const n = (x) => (x ?? 0).toLocaleString();
  const left = st.limit != null ? `${n(st.remaining)} of ${n(st.limit)} checks left this hour${st.resetsIn != null && st.remaining < st.limit ? `, resets in ${st.resetsIn} min` : ""}` : "";
  const who = st.login ? ` (@${esc(st.login)})` : "";
  const low = st.limit && st.remaining / st.limit < 0.1;
  const gh = !isMobile() && state.snap.edition !== "store";
  el.className = `gh-status ${st.using === "none" ? "none" : "ok"}${low ? " low" : ""}`;
  el.innerHTML =
    st.using === "token"
      ? `<b>✓ Using your token${who}.</b> ${left}.`
      : st.using === "gh"
        ? `<b>✓ Using your GitHub CLI login${who}</b>, as no token is set here. ${left}. A token pasted above would be used instead.`
        : `<b>No GitHub login.</b> ${left ? `${left}, shared by everything on this network. ` : ""}${gh ? "Sign in to the GitHub CLI (<code>gh auth login</code>) and Pakyard uses that, or paste a token above." : "Paste a token above to raise it to 5,000."}`;
}

async function saveSettings() {
  try {
    const saved = await invoke("settings_save", { settings: state.snap.settings });
    const s = state.snap.settings;
    for (const k of ["updateLastCheck", "updateLatest", "updateUrl", "updateAhead"]) s[k] = saved[k];
    applyTheme();
  } catch (e) {
    toast(String(e), true);
  }
}

function applyTheme() {
  const t = state.snap?.settings.theme || "system";
  const light = t === "light" || (t === "system" && matchMedia("(prefers-color-scheme: light)").matches);
  document.documentElement.dataset.theme = light ? "light" : "dark";
  setLanguage(state.snap?.settings.language || "system").catch(() => {});
}

function renderSettings(soft) {
  header("Settings", `Pakyard ${state.snap.version} · ${state.snap.platform.os} ${state.snap.platform.arch}`);
  if (soft && $("#settings-form")) return; // don't clobber what's being typed
  const s = state.snap.settings;
  // Hidden ones first, so they're easy to bring back.
  const mgrOrder = [...state.managers].sort((a, b) => s.hiddenManagers.includes(b.id) - s.hiddenManagers.includes(a.id) || a.system - b.system || a.name.localeCompare(b.name));
  const togg = mgrOrder
    .map((m) => {
      const hidden = s.hiddenManagers.includes(m.id);
      return `<div class="mgr-row${hidden ? " is-hidden" : ""}">
        <span class="mgr-name">${glyph(m.id)} ${esc(m.name)}${m.available ? "" : ' <span class="tag">not found</span>'}${hidden ? ' <span class="tag">hidden</span>' : ""}</span>
        <label class="check" title="Show it in the sidebar"><input type="checkbox" data-mgr="${esc(m.id)}" ${hidden ? "" : "checked"}> Sidebar</label>
        <label class="check" title="Include it in Check again, the scheduled checks and the Updates page"><input type="checkbox" data-mgr-check="${esc(m.id)}" ${isUnchecked(m.id) ? "" : "checked"} ${hidden || !m.available ? "disabled" : ""}> Update checks</label>
      </div>`;
    })
    .join("");
  $("#content").innerHTML = `<form class="settings" id="settings-form">
    <fieldset><legend>Updates</legend>
      <div class="set"><div>Check for new releases<p>Pakyard checks tracked apps in the background while it's open.</p></div>
        <select class="field" id="s-every">${[[0, "Never"], [1, "Every hour"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Daily"]]
          .map(([v, l]) => `<option value="${v}" ${s.checkEveryHours === v ? "selected" : ""}>${l}</option>`)
          .join("")}</select></div>
      <div class="set"><div>Check when Pakyard opens<p>As well as the schedule above. Opened again within 15 minutes of a check, it doesn't check again.</p></div>
        <label class="check"><input type="checkbox" id="s-onopen" ${s.checkOnOpen ? "checked" : ""}> Check on opening</label></div>
      ${
        isMobile() || state.snap.edition === "store"
          ? ""
          : `<div class="set"><div>Package managers and system updates<p>Background checks also ask every package manager and the system for updates.</p></div>
        <label class="check"><input type="checkbox" id="s-managers" ${s.checkManagers ? "checked" : ""}> Include them</label></div>`
      }
      ${
        isMobile()
          ? `<div class="set"><div>When Pakyard is closed<p>Android checks your apps every few hours in the background and notifies you. Nothing is sent anywhere but the release sites.</p></div>
        <label class="check"><input type="checkbox" id="s-bg" ${s.backgroundAndroid ? "checked" : ""}> Keep checking</label></div>
        <div class="set"><div>Home screen widget<p>How many apps have an update, on your home screen. Hold and stretch it wider to see it in words.</p></div>
        <button class="btn small" type="button" id="s-widget">Add the widget</button></div>
        <div class="set"><div>Second screen<p>On dual-screen devices, show what needs updating on the other screen.</p></div>
        <label class="check"><input type="checkbox" id="s-second" ${s.secondScreen ? "checked" : ""}> Use the second screen</label></div>`
          : ""
      }
      ${
        isMobile() || state.snap.edition === "store"
          ? ""
          : `<div class="set"><div>Keep the version an update replaces<p>So an app from releases can go back if the update breaks something. One copy of each app, only as long as it's the last one.</p></div>
        <label class="check"><input type="checkbox" id="s-keep" ${s.keepPrevious ? "checked" : ""}> Keep it</label></div>`
      }
      ${
        isMobile() || state.snap.edition === "store"
          ? ""
          : `<div class="set"><div>Mark security fixes<p>Shows which npm, pip, Cargo and gem updates fix a known vulnerability. It sends the names and versions of out-of-date packages to osv.dev, and nothing else, so it's off until you want it.</p></div>
        <label class="check"><input type="checkbox" id="s-security" ${s.securityCheck ? "checked" : ""}> Look them up</label></div>`
      }
      <div class="set"><div>Notifications<p>A system notification when something new is ready.</p></div>
        <div class="toolbar" style="margin:0"><label class="check"><input type="checkbox" id="s-notify" ${s.notify ? "checked" : ""}> Notify me</label><button class="btn small ghost" id="s-test-note">Test</button></div></div>
      <div class="set"><div>Send them to<p>The desktop, a <a href="#" data-href="https://iokig.com/rattleboard">Rattleboard</a> split-flap board, or both. When the board can't be reached, the desktop shows it instead.</p></div>
        <select class="field" id="s-notify-to">${[["desktop", "Desktop"], ["rattleboard", "Rattleboard"], ["both", "Both"]]
          .map(([v, l]) => `<option value="${v}" ${(s.notifyTo || "desktop") === v ? "selected" : ""}>${l}</option>`)
          .join("")}</select></div>
      <div class="set rb-set"><div>Rattleboard<p id="rb-sub">${spinner}</p></div><div id="rb-box" class="rb-box"></div></div>
    </fieldset>
    ${
      isMobile()
        ? ""
        : `<fieldset><legend>Pakyard</legend>
      <div class="set"><div>Start at login<p>Pakyard starts in the ${state.snap.platform.os === "macos" ? "menu bar" : "system tray"} without opening a window.</p></div>
        <label class="check"><input type="checkbox" id="s-login" ${s.launchAtLogin ? "checked" : ""}> Start with ${state.snap.platform.os === "macos" ? "macOS" : state.snap.platform.os === "windows" ? "Windows" : "the desktop"}</label></div>
      <div class="set"><div>${state.snap.platform.os === "macos" ? "Menu bar" : "System tray"} icon<p>Shows how many updates are waiting; closing the window keeps Pakyard running there.</p></div>
        <label class="check"><input type="checkbox" id="s-tray" ${s.tray ? "checked" : ""}> Show the icon</label></div>
    </fieldset>`
    }
    <fieldset><legend>Discover and the launcher</legend>
      <div class="set"><div>Pakyard's app lists<p>iokig's apps and the curated lists (developer tools, video, photo and more) from <a href="#" data-href="https://github.com/slastrina/pakyard/tree/main/catalog">Pakyard's repository</a>, refreshed daily. Anyone can suggest an app with a pull request.</p></div>
        <label class="check"><input type="checkbox" id="s-cat" ${s.catalogsOfficial ? "checked" : ""}> Show them</label></div>
      <div class="set"><div>Your own lists<p>A repository (owner/repo with a <code>catalog/index.json</code>), an https:// link to a list, or a file or folder on this ${isMobile() ? "device" : "computer"}: Pakyard's format, or an exported app list. Remove one here or in Discover.</p></div>
        <div class="cat-list">${s.catalogs.map((c, i) => `<div class="token-row"><code class="grow selectable">${esc(c)}</code><button class="btn small ghost" type="button" data-del-cat="${i}">✕</button></div>`).join("")}
          <div class="toolbar" style="margin:0"><button class="btn small" id="s-add-cat">+ Add a list</button><button class="btn small ghost" id="s-refresh-cat">Refresh now</button></div></div></div>
      ${
        isMobile()
          ? ""
          : `<div class="set"><div>Apps in the ${state.snap.platform.os === "macos" ? "menu bar" : "system tray"}<p>The icon's panel lists the launcher apps you switch on. Each app has its own switch in the Launcher.</p></div>
        <label class="check"><input type="checkbox" id="s-trayapps" ${s.trayApps ? "checked" : ""}> Show them</label></div>`
      }
    </fieldset>
    <fieldset id="perm-box" hidden><legend>Permissions</legend><div id="perm-rows"></div></fieldset>
    <fieldset><legend>About</legend>
      <div class="set"><div><a href="#" id="self-version" title="Release notes">Pakyard ${esc(state.snap.version)}</a><p id="self-status">${selfStatus()}</p></div>
        <div class="toolbar" style="margin:0">${
          state.snap.edition === "store"
            ? ""
            : `<label class="check"><input type="checkbox" id="s-selfcheck" ${s.updateCheck ? "checked" : ""}> Check daily</label><button class="btn small" id="s-selfnow">Check now</button>`
        }</div></div>
      <div class="set"><div>Welcome<p>The first-run choices: look, apps, background and updates.</p></div>
        <div><button class="btn small" id="s-welcome">Show it again</button></div></div>
      <div class="set"><div>Support Pakyard<p>Pakyard is free. If it saves you time, a coffee keeps it going.</p></div>
        <div><button class="btn kofi" id="s-kofi">♥ Support on Ko-fi</button></div></div>
    </fieldset>
    <fieldset id="tokens"><legend>Access tokens</legend>
      <div class="set"><div>GitHub token<p>Optional. Raises GitHub's limit from 60 to 5,000 checks an hour and reaches private repositories. Without one, Pakyard uses your GitHub CLI (gh) login if you have one.</p></div>
        <div class="token-row"><input class="field" type="password" id="s-gh" value="${esc(s.githubToken || "")}" placeholder="github_pat_…" autocomplete="off"><button class="btn small" type="button" data-test="github|github.com|s-gh">Test</button></div></div>
      <p class="gh-status" id="gh-status" aria-live="polite">${spinner} Checking what Pakyard uses for GitHub…</p>
      <div class="set"><div>GitLab token<p>For gitlab.com (read_api scope). It's never sent to any other server.</p></div>
        <div class="token-row"><input class="field" type="password" id="s-gl" value="${esc(s.gitlabToken || "")}" placeholder="glpat-…" autocomplete="off"><button class="btn small" type="button" data-test="gitlab|gitlab.com|s-gl">Test</button></div></div>
      <div class="set"><div>Other hosts<p>Codeberg, other Forgejo or Gitea servers, and self-hosted GitLab: a token for each host, used only there.</p></div>
        <div id="host-tokens">${Object.entries(s.hostTokens || {})
          .map(
            ([h, t], i) => `<div class="token-row" data-host-row><input class="field" data-host value="${esc(h)}" placeholder="codeberg.org" spellcheck="false" style="max-width:140px"><input class="field" type="password" data-token value="${esc(t)}" id="s-ht-${i}" autocomplete="off"><button class="btn small" type="button" data-test-host="s-ht-${i}">Test</button><button class="btn small ghost" type="button" data-del-host>✕</button></div>`
          )
          .join("")}<button class="btn small ghost" type="button" id="s-add-host">+ Add a host</button></div></div>
      <p class="meta" id="token-result" style="margin:4px 0 0"></p>
    </fieldset>
    ${
      state.managers.length
        ? `<fieldset><legend>Package managers</legend><p class="meta" style="margin:0 0 6px">Hide one from the sidebar, or keep it there but leave it out of update checks. Right-click one in the sidebar for the same.${s.hiddenManagers.length ? ` <b>${s.hiddenManagers.length} hidden</b>, listed first.` : ""}</p><div class="mgr-list">${togg}</div></fieldset>`
        : ""
    }
    ${
      isMobile() || state.snap.edition === "store"
        ? ""
        : `<fieldset><legend>Command line</legend>
      <p class="meta" style="margin:8px 0 4px">Ask your computer nicely: <code>pls install ripgrep</code>, <code>pls update</code>, <code>pls run deploy</code>. The same package managers, apps and shortcuts as this window, from any terminal.</p>
      <div id="cli-box"><div class="loading">${spinner}</div></div>
    </fieldset>
    <fieldset><legend>Shortcuts for pls run</legend>
      <p class="meta" style="margin:8px 0 4px">Give an app, a script or a command a short name, then start it with <code>pls run &lt;name&gt;</code>. Anything after the name is passed along.</p>
      <div id="sc-box"><div class="loading">${spinner}</div></div>
    </fieldset>
    <fieldset><legend>Agents</legend>
      <p class="meta" style="margin:8px 0 4px">Let AI agent apps see what needs updating and run updates for you, through Pakyard's MCP server and a skill that tells them when to. Pakyard shows every change to an app's config before making it, and backs the file up first.</p>
      <div id="agents-list"><div class="loading">${spinner} Looking for agent apps…</div></div>
    </fieldset>`
    }
    <fieldset><legend>Appearance</legend>
      <div class="set"><div>Theme</div><select class="field" id="s-theme">${["system", "dark", "light"]
        .map((t) => `<option value="${t}" ${s.theme === t ? "selected" : ""}>${t[0].toUpperCase() + t.slice(1)}</option>`)
        .join("")}</select></div>
      <div class="set"><div>Language<p>Anything not translated yet stays in English. <a href="#" data-href="https://github.com/slastrina/pakyard/tree/main/src/i18n">Help translate Pakyard</a></p></div><select class="field" id="s-lang">${[["system", "Same as the system"], ...Object.entries(LANGUAGES)]
        .map(([c, l]) => `<option value="${c}"${c === "system" ? "" : ' translate="no"'} ${(s.language || "system") === c ? "selected" : ""}>${l}</option>`)
        .join("")}</select></div>
    </fieldset>
    ${
      isMobile() || state.snap.edition === "store"
        ? ""
        : `<fieldset><legend>Another computer</legend>
      <div class="set"><div>Save this computer's setup<p>One file with your apps from releases, what you installed with each package manager and where it came from, shortcuts and settings. No tokens.</p></div>
        <div><button class="btn" id="s-setup-save">Save…</button></div></div>
      <div class="set"><div>Set up from a file<p>Open a saved setup here, see what's missing, and install the parts you pick.</p></div>
        <div><button class="btn" id="s-setup-open">Open…</button></div></div>
    </fieldset>`
    }
    <fieldset><legend>Your list</legend>
      <div class="set"><div>Import<p>A Pakyard export, another Android app updater's export, any JSON list of apps with a <code>url</code>, or repository links one per line. It merges with what's here: new apps are added, ones you already track are filled in, nothing is removed. Exports are always Pakyard's own format.</p></div>
        <div class="toolbar" style="margin:0"><button class="btn" id="s-import">From a file…</button><button class="btn ghost" id="s-paste">Paste links…</button></div></div>
      <div class="set"><div>Export<p>Your tracked apps and projects, without tokens.</p></div>
        <div><button class="btn" id="s-export">Export…</button></div></div>
    </fieldset>
    <p class="meta">Pakyard by <a href="#" id="s-iokig">iokig</a>. Your list stays on this device.</p>
  </form>`;
  const f = $("#settings-form");
  f.onsubmit = (e) => e.preventDefault();
  for (const b of f.querySelectorAll("button")) b.type = "button";
  const save = () => {
    s.checkEveryHours = Number($("#s-every").value);
    s.checkOnOpen = $("#s-onopen").checked;
    s.notify = $("#s-notify").checked;
    if ($("#s-notify-to")) s.notifyTo = $("#s-notify-to").value;
    if ($("#s-managers")) s.checkManagers = $("#s-managers").checked;
    if ($("#s-keep")) s.keepPrevious = $("#s-keep").checked;
    if ($("#s-security")) {
      const was = s.securityCheck;
      s.securityCheck = $("#s-security").checked;
      if (was !== s.securityCheck) for (const m of visibleManagers()) state.cache.delete(key(m.id, null, "outdated"));
    }
    if ($("#s-bg")) s.backgroundAndroid = $("#s-bg").checked;
    if ($("#s-second")) s.secondScreen = $("#s-second").checked;
    if ($("#s-login")) s.launchAtLogin = $("#s-login").checked;
    if ($("#s-tray")) s.tray = $("#s-tray").checked;
    if ($("#s-selfcheck")) s.updateCheck = $("#s-selfcheck").checked;
    const ghWas = s.githubToken || null;
    s.githubToken = $("#s-gh").value.trim() || null;
    s.gitlabToken = $("#s-gl").value.trim() || null;
    s.hostTokens = Object.fromEntries(
      [...f.querySelectorAll("[data-host-row]")]
        .map((r) => [r.querySelector("[data-host]").value.trim().toLowerCase().replace(/^https?:\/\//, "").replace(/\/.*$/, ""), r.querySelector("[data-token]").value.trim()])
        .filter(([h, t]) => h && t)
    );
    s.theme = $("#s-theme").value;
    s.language = $("#s-lang").value;
    if ($("#s-cat")) {
      const was = s.catalogsOfficial;
      s.catalogsOfficial = $("#s-cat").checked;
      if (was !== s.catalogsOfficial) setTimeout(() => loadCatalog(), 50);
    }
    if ($("#s-trayapps")) s.trayApps = $("#s-trayapps").checked;
    s.hiddenManagers = [...f.querySelectorAll("[data-mgr]")].filter((c) => !c.checked).map((c) => c.dataset.mgr);
    s.uncheckedManagers = [...f.querySelectorAll("[data-mgr-check]")].filter((c) => !c.checked).map((c) => c.dataset.mgrCheck);
    const saving = saveSettings();
    if (ghWas !== s.githubToken) saving.then(showGithubStatus);
    renderNav();
  };
  for (const el of f.querySelectorAll("select, input[type=checkbox]")) el.onchange = save;
  showGithubStatus();
  for (const el of f.querySelectorAll("input[type=password], [data-host]")) el.onchange = save;
  const result = $("#token-result");
  const test = async (kind, host, inputId) => {
    result.textContent = `Testing ${host}…`;
    try {
      result.textContent = await invoke("token_test", { kind, host, token: $("#" + inputId).value || null });
    } catch (e) {
      result.textContent = String(e);
    }
  };
  for (const b of f.querySelectorAll("[data-test]")) {
    const [kind, host, id] = b.dataset.test.split("|");
    b.onclick = () => test(kind, host, id);
  }
  for (const b of f.querySelectorAll("[data-test-host]")) {
    b.onclick = () => {
      const host = b.closest("[data-host-row]").querySelector("[data-host]").value.trim();
      if (!host) return (result.textContent = "Type the host first, like codeberg.org");
      test(host.includes("gitlab") ? "gitlab" : "forgejo", host, b.dataset.testHost);
    };
  }
  for (const b of f.querySelectorAll("[data-del-host]")) b.onclick = () => { b.closest("[data-host-row]").remove(); save(); };
  $("#s-add-host").onclick = () => {
    s.hostTokens = { ...(s.hostTokens || {}), "": "" };
    renderSettings(false);
  };
  $("#s-import").onclick = importFile;
  $("#s-welcome").onclick = () => showWelcome(true);
  loadRattleboard();
  loadMacPerms();
  $("#s-add-cat").onclick = async () => { await addCatalog(); renderSettings(false); };
  $("#s-refresh-cat").onclick = () => { loadCatalog(true); toast("Refreshing the app lists"); };
  for (const b of f.querySelectorAll("[data-del-cat]")) b.onclick = async () => { await removeCatalog(s.catalogs[Number(b.dataset.delCat)].trim()); renderSettings(false); };
  for (const a of f.querySelectorAll("a[data-href]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.dataset.href }); };
  $("#s-kofi").onclick = () => invoke("open_url", { url: "https://ko-fi.com/slastrina" });
  $("#s-test-note").onclick = () => notifyTest();
  if ($("#s-widget")) $("#s-widget").onclick = async () => {
    if (!(await invoke("widget_add").catch(() => false))) toast("Your home screen can't add it from here: hold an empty spot on it, then Widgets → Pakyard", true);
  };
  const now = $("#s-selfnow");
  if (now) now.onclick = selfCheck;
  wireSelfActions();
  $("#s-paste").onclick = importList;
  $("#s-export").onclick = exportFile;
  if ($("#s-setup-save")) {
    $("#s-setup-save").onclick = (e) => saveSetup(e.currentTarget);
    $("#s-setup-open").onclick = (e) => openSetup(e.currentTarget);
  }
  $("#s-iokig").onclick = (e) => { e.preventDefault(); invoke("open_url", { url: "https://iokig.com" }); };
  if ($("#agents-list")) loadAgents();
  if ($("#cli-box")) loadCli();
  if ($("#sc-box")) loadShortcuts();
}

// ── Settings → Command line and shortcuts ───────────────────────────────────────────
async function loadCli(st, name = "pls") {
  const box = $("#cli-box");
  if (!box) return;
  try {
    st = st || (await invoke("cli_status", { name }));
  } catch (e) {
    box.innerHTML = `<div class="notice bad">${esc(e)}</div>`;
    return;
  }
  const cmd = st.name || name;
  box.innerHTML = st.path
    ? `<div class="set"><div><code>${esc(cmd)}</code> <span class="tag good">ready</span><p>Open a terminal and try <code>${esc(cmd)} help</code>. The launcher is at <code>${esc(st.path)}</code>.</p>
        ${st.pathHint ? `<p class="error-text selectable">${esc(st.pathHint)}</p>` : ""}</div>
        <div><button class="btn small ghost" type="button" id="cli-remove">Remove</button></div></div>`
    : `<div class="set"><div>Add the <code>${esc(cmd)}</code> command<p>${
        st.conflict
          ? `<span class="error-text">Something else is already called ${esc(cmd)} (<code>${esc(st.conflict)}</code>).</span> Pick another name.`
          : "Puts a small launcher on your PATH that runs Pakyard's command line."
      }</p></div>
        <div class="toolbar" style="margin:0"><input class="field" id="cli-name" value="${esc(cmd)}" spellcheck="false" style="max-width:110px">
        <button class="btn small primary" type="button" id="cli-add">Add</button></div></div>`;
  $("#cli-remove", box)?.addEventListener("click", async () => loadCli(await invoke("cli_remove")));
  const add = $("#cli-add", box);
  if (add) {
    const input = $("#cli-name", box);
    input.onchange = () => loadCli(null, input.value.trim() || "pls");
    add.onclick = async () => {
      try {
        const n = input.value.trim() || "pls";
        loadCli(await invoke("cli_install", { name: n }), n);
        toast(`Ready: open a terminal and type ${n} help`);
      } catch (e) {
        toast(String(e), true);
      }
    };
  }
}

async function loadShortcuts(list) {
  const box = $("#sc-box");
  if (!box) return;
  try {
    list = list || (await invoke("shortcuts_list"));
  } catch (e) {
    box.innerHTML = `<div class="notice bad">${esc(e)}</div>`;
    return;
  }
  const kinds = { app: "app", file: "file or script", command: "command" };
  box.innerHTML =
    list
      .map(
        (s) => `<div class="set"><div><code>pls run ${esc(s.name)}</code><p class="selectable">${esc(s.target)} · ${kinds[s.kind] || s.kind}${s.dir ? ` · in ${esc(s.dir)}` : ""}</p></div>
        <div><button class="btn small ghost danger" type="button" data-sc-del="${esc(s.name)}">Delete</button></div></div>`
      )
      .join("") +
    `<div class="set"><div>New shortcut<p>A name, then what it runs: pick an app or script, or type a command like <code>npm run dev</code>.</p></div>
      <div class="sc-form"><input class="field" id="sc-name" placeholder="name" spellcheck="false">
      <input class="field" id="sc-target" placeholder="app, script or command" spellcheck="false">
      <div class="toolbar" style="margin:0"><button class="btn small ghost" type="button" id="sc-pick">Choose…</button>
      <button class="btn small ghost" type="button" id="sc-dir" title="Run it in this folder">Folder…</button>
      <button class="btn small primary" type="button" id="sc-add">Add</button></div>
      <p class="meta" id="sc-dir-label" hidden></p></div></div>`;
  let dir = null;
  for (const b of box.querySelectorAll("[data-sc-del]")) b.onclick = async () => loadShortcuts(await invoke("shortcut_remove", { name: b.dataset.scDel }));
  const dialog = window.__TAURI__.dialog;
  $("#sc-pick", box).onclick = async () => {
    const mac = state.snap.platform.os === "macos";
    const p = await dialog.open({ multiple: false, directory: false, defaultPath: mac ? "/Applications" : undefined });
    if (p) {
      $("#sc-target", box).value = p;
      if (!$("#sc-name", box).value) $("#sc-name", box).value = p.split(/[\\/]/).pop().replace(/\.(app|exe|sh|cmd|bat|ps1|AppImage)$/i, "").toLowerCase().replace(/[^a-z0-9._-]+/g, "-");
    }
  };
  $("#sc-dir", box).onclick = async () => {
    dir = await dialog.open({ directory: true, multiple: false });
    const l = $("#sc-dir-label", box);
    l.hidden = !dir;
    l.textContent = dir ? `Runs in ${dir}` : "";
  };
  $("#sc-add", box).onclick = async () => {
    try {
      loadShortcuts(await invoke("shortcut_add", { name: $("#sc-name", box).value, target: $("#sc-target", box).value, dir }));
    } catch (e) {
      toast(String(e), true);
    }
  };
}

async function loadAgents(view) {
  const box = $("#agents-list");
  if (!box) return;
  try {
    view = view || (await invoke("agents_list"));
  } catch (e) {
    box.innerHTML = `<div class="notice bad">${esc(e)}</div>`;
    return;
  }
  const rows = [...view.harnesses].sort((a, b) => b.installed - a.installed || a.name.localeCompare(b.name));
  box.innerHTML =
    (view.warning ? `<div class="notice">${esc(view.warning)}</div>` : "") +
    rows
      .map(
        (h) => `<div class="set"><div>${esc(h.name)} ${h.connected ? '<span class="tag good">connected</span>' : h.installed ? "" : '<span class="tag">not found</span>'}
        <p>${esc(h.note || (h.skill ? "MCP server and the Pakyard skill" : "MCP server"))} · <code>${esc(h.config)}</code></p></div>
        <div>${
          h.connected
            ? `<button class="btn small ghost" type="button" data-agent="${esc(h.id)}" data-connect="0">Disconnect</button>`
            : `<button class="btn small${h.installed ? " primary" : ""}" type="button" data-agent="${esc(h.id)}" data-connect="1">Connect</button>`
        }</div></div>`
      )
      .join("");
  for (const b of box.querySelectorAll("[data-agent]")) {
    b.onclick = () => connectAgent(b.dataset.agent, b.dataset.connect === "1", rows.find((h) => h.id === b.dataset.agent));
  }
}

async function connectAgent(id, connect, h) {
  let preview;
  try {
    preview = await invoke("agents_preview", { id, connect });
  } catch (e) {
    return toast(String(e), true);
  }
  if (!preview.files.length) return toast(`${h.name} is already ${connect ? "connected" : "disconnected"}`);
  const body = preview.files
    .map(
      (f) => `<h4 style="margin:12px 0 6px;font-size:12.5px">${f.action === "create" ? "Create" : f.action === "delete" ? "Remove" : "Edit"} <code>${esc(f.path)}</code></h4>
      <pre class="diff">${f.diff.map((l) => `<span class="${l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : ""}">${esc(l)}</span>`).join("\n")}</pre>`
    )
    .join("");
  const ok = await modal({
    title: `${connect ? "Connect" : "Disconnect"} ${h.name}`,
    sub: connect ? `${esc(h.name)} will start Pakyard's MCP server when it needs it. Restart ${esc(h.name)} afterwards.` : "Takes out exactly what Pakyard added.",
    body,
    actions: [{ label: "Cancel", value: false, kind: "ghost" }, { label: connect ? "Connect" : "Disconnect", value: true, kind: "primary" }],
  });
  if (ok !== true) return;
  try {
    loadAgents(await invoke("agents_apply", { id, connect, token: preview.token }));
    toast(connect ? `${h.name} is connected. Restart it to pick up Pakyard.` : `${h.name} is disconnected`);
  } catch (e) {
    toast(String(e), true);
  }
}


function selfStatus() {
  const me = state.self;
  if (!me) return "Checking…";
  if (me.waiting) return `Version ${esc(me.waiting)} is installed. <a href="#" id="self-notes">What's new</a> · <button class="btn small primary" data-self-restart>Restart</button>`;
  if (me.newer) {
    const how =
      me.how === "install"
        ? `<button class="btn small primary" id="self-install">Update and restart</button>`
        : me.how === "homebrew"
          ? `Run <code>brew upgrade --cask pakyard</code>.`
          : `<a href="#" id="self-open">Download it</a>.`;
    return `Version ${esc(me.latest)} is out. <a href="#" id="self-notes">What's new</a> · ${how}`;
  }
  if (me.ahead) return `You have the newest version for ${esc(OS_NAMES[state.snap.platform.os])}. ${esc(me.ahead)} is out for other systems.`;
  return me.latest ? "You have the newest version." : "Up to date as far as Pakyard knows.";
}

// Homebrew updates Pakyard without quitting it: look for a newer copy on disk when a command
// finishes and when the window comes back to the front.
async function checkWaiting() {
  const me = await invoke("self_info").catch(() => null);
  if (!me || (me.waiting || null) === (state.self?.waiting || null)) return;
  state.self = me;
  renderNav();
  if (["updates", "settings"].includes(state.view.kind)) rerender();
}

async function restartUpdated() {
  if (state.running.size) return toast("Something is still installing: restart when it's done", true);
  try {
    await invoke("restart_updated");
  } catch (e) {
    toast(String(e), true);
  }
}
// One listener for every Restart button: the sources pane, Updates and Settings.
document.addEventListener("click", (e) => {
  if (e.target.closest?.("[data-self-restart]")) restartUpdated();
});

function wireSelfActions() {
  $("#self-install")?.addEventListener("click", async (e) => {
    e.target.disabled = true;
    e.target.textContent = "Downloading…";
    try {
      await invoke("install_update");
    } catch (err) {
      toast(String(err), true);
      e.target.disabled = false;
      e.target.textContent = "Update and restart";
    }
  });
  $("#self-open")?.addEventListener("click", (e) => {
    e.preventDefault();
    invoke("open_update", { url: null });
  });
  for (const id of ["self-notes", "self-version"]) {
    $("#" + id)?.addEventListener("click", (e) => {
      e.preventDefault();
      releaseNotes();
    });
  }
}

// A little Markdown for release notes: escaped first, then headings, lists, code, bold and
// links (https only).
function md(text) {
  const inline = (t) =>
    esc(t)
      .replace(/`([^`]+)`/g, "<code>$1</code>")
      .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
      .replace(/\[([^\]]+)\]\((https:\/\/[^)\s"]+)\)/g, '<a href="$2" data-ext>$1</a>')
      // Bare links (a pull request, a compare view): clickable, shown without the scheme.
      .replace(/(^|[\s(])(https:\/\/[^\s<)"]+)/g, (_, pre, url) => `${pre}<a href="${url}" data-ext>${url.replace(/^https:\/\//, "")}</a>`);
  const out = [];
  let list = false, code = null;
  for (const line of String(text).split("\n")) {
    if (line.startsWith("```")) {
      if (code) { out.push(`<pre>${esc(code.join("\n"))}</pre>`); code = null; } else code = [];
      continue;
    }
    if (code) { code.push(line); continue; }
    if (/^\s*(-{3,}|\*{3,})\s*$/.test(line)) continue;
    const li = line.match(/^\s*[-*] (.*)/);
    if (!li && list) { out.push("</ul>"); list = false; }
    const h = line.match(/^#{1,4} (.*)/);
    if (h) out.push(`<h5>${inline(h[1])}</h5>`);
    else if (li) { if (!list) { out.push("<ul>"); list = true; } out.push(`<li>${inline(li[1])}</li>`); }
    else if (line.trim()) out.push(`<p>${inline(line)}</p>`);
  }
  if (list) out.push("</ul>");
  if (code) out.push(`<pre>${esc(code.join("\n"))}</pre>`);
  return out.join("");
}

// Release notes: anything newer first (marked new), then this version and the ones before.
async function releaseNotes() {
  const current = state.snap.version;
  const shown = modal({
    title: "Release notes",
    sub: `You have Pakyard ${esc(current)}`,
    body: `<div id="rn" class="loading">${spinner} Asking GitHub…</div>`,
    actions: [
      { label: "All releases", value: "open", kind: "ghost" },
      { label: "Close", value: "close", kind: "primary" },
    ],
  });
  try {
    const list = await invoke("release_history");
    const el = $("#rn");
    if (!el) return;
    el.className = "";
    el.innerHTML = list.length
      ? list
          .map((n) => {
            const tag = newer(n.version, current) ? '<span class="tag accent">new</span>' : n.version === current ? '<span class="tag good">yours</span>' : "";
            return `<h4 class="rn-head">${esc(n.version)} ${tag}<small>${esc(n.date)}</small></h4><div class="md selectable">${n.notes ? md(n.notes) : "<p>No notes for this one.</p>"}</div>`;
          })
          .join("")
      : "<p class=\"meta\">No releases published yet.</p>";
    // Open on this version (or the newest one you don't have yet).
    const first = el.querySelector(".tag.accent")?.closest("h4") || [...el.querySelectorAll("h4")].find((h) => h.textContent.startsWith(current + " "));
    first?.scrollIntoView({ block: "start" });
    for (const a of el.querySelectorAll("a[data-ext]")) a.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: a.href }); };
  } catch (e) {
    const el = $("#rn");
    if (el) el.outerHTML = `<div class="notice bad selectable">${esc(String(e))}</div>`;
  }
  if ((await shown) === "open") invoke("open_update", { url: null });
}

async function selfCheck() {
  try {
    const r = await invoke("check_for_updates");
    state.self = await invoke("self_info");
    toast(r.newer ? `Pakyard ${r.latest} is out` : state.self?.ahead ? `Pakyard ${state.self.ahead} isn't out for this device yet` : "Pakyard is up to date");
  } catch (e) {
    toast(String(e), true);
  }
  const el = $("#self-status");
  if (el) {
    el.innerHTML = selfStatus();
    wireSelfActions();
  }
  renderNav();
}

async function notifyTest() {
  const n = T.notification;
  try {
    let ok = await n.isPermissionGranted();
    if (!ok) ok = (await n.requestPermission()) === "granted";
    if (!ok) return toast("Notifications are turned off for Pakyard in the system settings", true);
    n.sendNotification({ title: "Pakyard", body: "Notifications work. You'll hear about new versions here." });
  } catch (e) {
    toast(String(e), true);
  }
}

async function importFile() {
  try {
    const path = await dialog.open({ multiple: false, filters: [{ name: "Lists", extensions: ["json", "txt"] }] });
    if (!path) return;
    const r = await invoke("import_path", { path });
    afterImport(r);
  } catch (e) {
    toast(String(e), true);
  }
}

async function importList() {
  const text = await modal({
    title: "Import apps",
    sub: "Paste repository links (one per line) or an exported JSON list. It merges with what you already track.",
    body: `<textarea class="field" id="imp" rows="10" style="width:100%" placeholder="https://github.com/owner/app"></textarea>`,
    actions: [{ label: "Cancel", value: null, kind: "ghost" }, { label: "Import", kind: "primary", value: (d) => $("#imp", d).value }],
  });
  if (!text) return;
  try {
    afterImport(await invoke("import_data", { text }));
  } catch (e) {
    toast(String(e), true);
  }
}

/// Settings, at Access tokens.
function openTokens() {
  go({ kind: "settings" });
  setTimeout(() => $("#tokens")?.scrollIntoView({ block: "start" }), 60);
}

let sharedBusy = false;
async function takeShared() {
  if (sharedBusy) return;
  sharedBusy = true;
  try {
    const got = await invoke("shared_take").catch(() => null);
    // The widget or a notification, rather than a file.
    if (got?.open === "settings") openTokens();
    else if (got?.open === "updates") go({ kind: "updates" });
    const text = got?.text?.trim();
    if (!text) return;
    // A single link to a list (shared from a browser) is fetched; a repository link, or a
    // file's contents, is imported as it is.
    const one = !/\s/.test(text) && /^https?:\/\//.test(text) ? text : null;
    const fetchIt = one && (/\.json(\?|#|$)/i.test(one) || /\/releases\/download\//.test(one) || /raw\.githubusercontent\.com|gist\.githubusercontent\.com/.test(one));
    let count = "";
    if (!one) {
      try {
        const v = JSON.parse(text);
        const list = Array.isArray(v) ? v : v.apps;
        if (Array.isArray(list)) count = ` (${plural(list.length, "app")})`;
      } catch {}
    }
    const what = got.name ? `<code>${esc(got.name)}</code>${count}` : one ? `<code>${esc(one)}</code>` : `the shared list${count}`;
    const ok = await modal({
      title: one && !fetchIt ? "Track this app?" : "Import these apps?",
      sub: `Pakyard adds the apps in ${what} to the ones you track. Ones you already track are filled in, nothing is removed.`,
      actions: [{ label: "Cancel", value: false, kind: "ghost" }, { label: one && !fetchIt ? "Track it" : "Import", value: true, kind: "primary" }],
    });
    if (ok !== true) return;
    toast("Importing…");
    afterImport(await (fetchIt ? invoke("import_url", { url: one }) : invoke("import_data", { text })));
    go({ kind: "apps" });
  } catch (e) {
    toast(String(e), true);
  } finally {
    sharedBusy = false;
  }
}

async function afterImport(r) {
  const n = (k, one, many = one + "s") => `${k} ${k === 1 ? one : many}`;
  const parts = [
    r.added ? `added ${n(r.added, "app")}` : "",
    r.merged ? `filled in ${r.merged} you already track` : "",
    r.unchanged ? `${r.unchanged} already here` : "",
    r.workspaces ? n(r.workspaces, "project") : "",
  ].filter(Boolean);
  const said = parts.length ? parts.join(", ") : "Nothing new to import";
  toast(said.charAt(0).toUpperCase() + said.slice(1));
  // Links Pakyard can't follow (a store page rather than a repository): say which.
  if (r.unsupported?.length) {
    modal({
      title: `${n(r.unsupported.length, "app")} not imported`,
      sub: "Their links are download pages or stores, not repositories. Pakyard follows releases on GitHub, GitLab, Codeberg, other Forgejo or Gitea hosts, F-Droid and IzzyOnDroid: if one of these publishes there too, add it with that link.",
      body: `<ul class="plain-list">${r.unsupported.map((x) => `<li>${esc(x)}</li>`).join("")}</ul>`,
      actions: [{ label: "OK", value: true, kind: "primary" }],
    });
  }
  adoptSnapshot(await invoke("snapshot"));
  renderNav();
  render();
}

async function exportFile() {
  try {
    const path = await dialog.save({ defaultPath: "pakyard.json", filters: [{ name: "JSON", extensions: ["json"] }] });
    if (!path) return;
    await invoke("export_to", { path });
    toast("Exported");
  } catch (e) {
    toast(String(e), true);
  }
}

// ── Setting up another computer ─────────────────────────────────────────────────────
async function busyWith(btn, work) {
  btn.disabled = true;
  try {
    await work();
  } catch (e) {
    toast(String(e), true);
  } finally {
    btn.disabled = false;
  }
}

const saveSetup = (btn) => busyWith(btn, async () => {
  const path = await dialog.save({ defaultPath: "pakyard-setup.json", filters: [{ name: "JSON", extensions: ["json"] }] });
  if (!path) return;
  toast("Asking every package manager what you've installed…");
  await invoke("setup_save", { path });
  toast("Saved this computer's setup");
});

const openSetup = (btn) => busyWith(btn, async () => {
  const path = await dialog.open({ multiple: false, filters: [{ name: "JSON", extensions: ["json"] }] });
  if (!path) return;
  toast("Comparing it with this computer…");
  const [plan, text] = await invoke("setup_open", { path });
  await applySetup(plan, text);
});

async function applySetup(plan, text) {
  const todo = plan.parts.filter((p) => p.available && (p.missing.length || p.sources.length));
  const absent = plan.parts.filter((p) => !p.available && !p.otherSystem);
  const elsewhere = plan.parts.filter((p) => p.otherSystem);
  const done = plan.parts.filter((p) => p.available && !p.missing.length && !p.sources.length);
  const pick = (id, title, names, checked = true) => `<div class="setup-part"><label class="check"><input type="checkbox" data-part="${esc(id)}" ${checked ? "checked" : ""}> <b>${title}</b></label>${
    names.length ? `<details><summary>${plural(names.length, "item")}</summary><p class="meta" translate="no">${names.map(esc).join(", ")}</p></details>` : ""}</div>`;
  const body = [
    plan.apps.length ? pick("apps", "Apps from releases", plan.apps) : "",
    ...todo.map((p) => pick(`m:${p.manager}`, `<span translate="no">${esc(p.name)}</span>`, [...p.sources.map((s) => s.name), ...p.missing.map((x) => x.name)])),
    plan.shortcuts.length ? pick("shortcuts", "Shortcuts for pls run", plan.shortcuts) : "",
    plan.settings ? pick("settings", "Pakyard's settings", [], false) : "",
    absent.length ? `<div class="notice"><span>Not on this computer yet, so left out:</span> <span translate="no">${absent.map((p) => `${esc(p.name)} (${p.missing.length})`).join(", ")}</span>. <span>Install them from the sidebar, then open the file again.</span></div>` : "",
    done.length ? `<p class="meta"><span>All here already:</span> <span translate="no">${done.map((p) => esc(p.name)).join(", ")}</span></p>` : "",
    elsewhere.length ? `<p class="meta"><span>For another system:</span> <span translate="no">${elsewhere.map((p) => esc(p.name)).join(", ")}</span></p>` : "",
  ].join("");
  const some = todo.length || plan.apps.length || plan.shortcuts.length || plan.settings;
  const picked = await modal({
    title: "Set up this computer",
    sub: "Pick what to bring over. Nothing here is removed or replaced.",
    body: `<div class="setup">${body}</div>`,
    actions: [
      { label: "Cancel", value: null, kind: "ghost" },
      ...(some ? [{ label: "Set up", kind: "primary", value: (d) => [...d.querySelectorAll("[data-part]:checked")].map((c) => c.dataset.part) }] : []),
    ],
  });
  if (!Array.isArray(picked) || !picked.length) return;
  const ids = await invoke("setup_apply", { text, apps: picked.includes("apps"), settings: picked.includes("settings"), shortcuts: picked.includes("shortcuts") });
  adoptSnapshot(await invoke("snapshot"));
  applyTheme();
  renderNav();
  go({ kind: "updates" });
  const since = Date.now();
  const jobs = [];
  for (const p of todo.filter((x) => picked.includes(`m:${x.manager}`))) {
    // Each manager runs its own queue, so the sources are there before the packages.
    for (const src of p.sources) jobs.push(runTask({ manager: p.manager, dir: null, action: "addsource", source: src, title: `Adding ${src.name} to ${p.name}`, quiet: true }));
    for (const pkg of p.missing) jobs.push(runTask({ manager: p.manager, dir: null, action: "install", pkg, title: `Installing ${pkg.name} (${p.name})`, quiet: true }));
  }
  for (const id of ids) await installApp(id);
  await Promise.all(jobs);
  const failed = [...state.tasks].filter(([, t]) => t.scope && t.started >= since && t.done && !t.ok && !t.cancelled).map(([id, t]) => ({ name: t.title, lines: errorLines(t.lines), id }));
  if (failed.length) reportFailures("Setting up this computer", failed);
  else toast("This computer is set up");
}

// ── Clean up ────────────────────────────────────────────────────────────────────────
// What old versions, caches and leftover dependencies take up, and a button for each.
function canCleanUp() {
  return !isMobile() && state.snap.edition !== "store";
}

async function scanCleanup() {
  state.cleanup = { ...state.cleanup, loading: true };
  rerender();
  try {
    state.cleanup = { items: await invoke("cleanup_scan") };
  } catch (e) {
    state.cleanup = { items: [], error: String(e) };
  }
  rerender();
}

const cleanWho = (i) => (i.manager === "pakyard" ? "Pakyard" : mgrMeta(i.manager)?.name || i.manager);
// Copies kept for going back are only cleared when asked for by name.
const cleanable = (items) => items.filter((i) => i.id !== "previous");

function renderCleanup() {
  if (state.cleanupFor !== state.view) { state.cleanupFor = state.view; scanCleanup(); }
  const { items = [], loading, error } = state.cleanup || {};
  const total = items.reduce((n, i) => n + (i.bytes || 0), 0);
  const busyNow = items.some((i) => busy(i.manager, null, `clean:${i.id}`));
  header("Clean up", loading ? "Adding it up…" : total ? `${size(total)} can be freed` : "What old versions and caches take up", [
    { label: "Look again", icon: ICON_REFRESH, onClick: scanCleanup },
    ...(cleanable(items).length > 1 ? [{ label: "Clear all…", kind: "primary", disabled: busyNow || loading, onClick: () => cleanUp(cleanable(items)) }] : []),
  ]);
  const row = (i) => {
    const at = busy(i.manager, null, `clean:${i.id}`);
    return `<div class="row clean-row"><div><div class="name">${tr(esc(i.title))}</div><div class="meta"><span translate="no">${esc(cleanWho(i))}</span> · <span>${esc(i.detail)}</span></div></div>
      <span class="ver">${i.bytes ? size(i.bytes) : ""}</span>
      <div class="actions"><button class="btn small" data-clean="${esc(i.id)}" ${at ? "disabled" : ""}>${at ? spinner : "Clear…"}</button></div></div>`;
  };
  const c = $("#content");
  c.innerHTML = error
    ? `<div class="notice bad selectable">${esc(error)}</div>`
    : items.length
      ? `<div class="list">${items.map(row).join("")}</div><p class="meta" style="margin-top:12px">Your apps, packages and projects aren't touched. A size is only shown where it can be known beforehand.</p>`
      : loading
        ? `<div class="loading">${spinner} Looking through every package manager…</div>`
        : `<div class="empty"><h3>Nothing to clean up</h3><p>No old versions, caches or unused dependencies worth clearing.</p></div>`;
  for (const b of c.querySelectorAll("[data-clean]")) b.onclick = () => cleanUp(items.filter((i) => i.id === b.dataset.clean));
}

async function cleanUp(items) {
  const n = items.reduce((t, i) => t + (i.bytes || 0), 0);
  const ok = await modal({
    title: items.length === 1 ? `Clear this?` : "Clear all of these?",
    sub: n ? `About ${size(n)}. It can't be undone.` : "It can't be undone.",
    body: `<ul class="plain-list">${items.map((i) => `<li><b>${esc(i.title)}</b> · <span translate="no">${esc(cleanWho(i))}${i.bytes ? ` · ${size(i.bytes)}` : ""}</span><div class="meta">${esc(i.detail)}</div>${i.command ? `<code>${esc(i.command)}</code>` : ""}</li>`).join("")}</ul>`,
    actions: [{ label: "Cancel", value: false, kind: "ghost" }, { label: "Clear", value: true, kind: "primary" }],
  });
  if (ok !== true) return;
  // One lane per manager, so two of its clean-ups don't fight over its lock.
  const did = await Promise.all(items.map((i) => runTask({ manager: i.manager, dir: null, action: "clean", pkg: { id: `clean:${i.id}` }, title: `Clearing: ${i.title} (${cleanWho(i)})`, quiet: true, call: (task) => invoke("cleanup_run", { task, id: i.id }) })));
  if (did.every(Boolean)) toast(n ? `About ${size(n)} freed` : "Cleared");
  if (items.some((i) => i.id === "previous")) adoptSnapshot(await invoke("snapshot"));
  scanCleanup();
}

// ── Start ───────────────────────────────────────────────────────────────────────────
async function start() {
  adoptSnapshot(await invoke("snapshot"));
  document.documentElement.dataset.os = state.snap.platform.os;
  try {
    const last = JSON.parse(localStorage.getItem("pakyard.view") || "null");
    if (last && ["updates", "apps", "settings", "discover", "launcher", "history", ...(canCleanUp() ? ["cleanup"] : []), ...(phoneOn() ? ["phone"] : [])].includes(last.kind)) state.view = last;
  } catch {}
  applyTheme();
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", applyTheme);
  renderNav();
  render();

  $("#nav-settings").onclick = () => go({ kind: "settings" });
  $("#iokig-card").onclick = (e) => {
    const a = e.target.closest("[data-href]");
    if (a) invoke("open_url", { url: a.dataset.href });
  };
  $("#menu-btn").onclick = () => { drawer(true); $("#nav .active, #nav button")?.focus({ preventScroll: true }); };
  $("#scrim").onclick = () => drawer(false);
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && $("#shell").classList.contains("drawer")) { drawer(false); $("#menu-btn").focus(); } });
  $("#activity-bar").onclick = () => openActivity(!$("#activity").classList.contains("open"));
  if (matchMedia("(pointer: coarse)").matches) pullToRefresh();

  // Android: an app list opened with Pakyard or shared to it. Asked for at start and each
  // time Pakyard comes back to the front (a share while it's open arrives then).
  if (state.snap.platform.os === "android") {
    takeShared();
    document.addEventListener("visibilitychange", () => { if (!document.hidden) { takeShared(); invoke("app_opened"); } });
  }

  await listen("task", ({ payload }) => {
    const t = taskFor(payload.task, payload.task.startsWith("app:") ? "Installing" : "Working");
    if (payload.line != null) {
      t.lines.push(payload.line);
      if (follow(t, payload.line)) rerender();
    }
    if (payload.done) {
      t.done = true;
      t.ok = payload.ok;
      t.warn = !!payload.warn;
      checkWaiting();
    }
    renderActivity();
  });
  // A host stopped answering for a while: one message, not an error on every app.
  const limitedAt = new Map(); // host → when it was last said
  await listen("rate-limited", ({ payload }) => {
    if (Date.now() - (limitedAt.get(payload.host) || 0) < 60_000) return;
    limitedAt.set(payload.host, Date.now());
    const who = payload.host === "github.com" ? "GitHub" : payload.host;
    const missed = `${who} is limiting requests, so ${plural(payload.count, "app")} ${payload.count === 1 ? "wasn't" : "weren't"} checked this time.`;
    // `help` is the host's page on making a token: none when one is in use already.
    if (payload.help) toast(`${missed} An access token raises the limit: ${isMobile() ? "tap" : "click"} to see how to make one.`, true, () => { openTokens(); invoke("open_url", { url: payload.help }); });
    else toast(`${missed} See Access tokens in Settings.`, true, openTokens);
  });
  await listen("progress", ({ payload }) => {
    if (payload.stage === "done") state.progress.delete(payload.app);
    else state.progress.set(payload.app, payload);
    if (state.view.kind === "apps" || state.view.kind === "updates") rerender();
  });
  await listen("navigate", ({ payload }) => {
    if (payload === "settings") go({ kind: "settings" });
    else if (payload === "tokens") openTokens();
    else if (payload === "updates") go({ kind: "updates" });
    else if (payload === "launcher") go({ kind: "launcher" });
    else if (payload === "history") go({ kind: "history" });
    else if (payload === "cleanup" && canCleanUp()) go({ kind: "cleanup" });
    else if (payload === "discover") go({ kind: "discover" });
    else if (payload === "check") {
      go({ kind: "updates" });
      refreshEverything();
    }
  });
  await listen("self-update", async () => {
    state.self = await invoke("self_info");
    renderNav();
  });
  await listen("background-outdated", ({ payload }) => {
    state.cache.set(key(payload.manager, null, "outdated"), { status: "ok", data: payload.packages.filter((p) => !p.held), held: payload.packages.filter((p) => p.held), at: Date.now() });
    renderNav();
    rerender();
  });
  window.addEventListener("focus", checkWaiting);
  invoke("self_info").then((me) => {
    state.self = me;
    renderNav();
  });
  if (state.snap.settings.notify && T.notification) {
    T.notification.isPermissionGranted().then((ok) => ok || T.notification.requestPermission()).catch(() => {});
  }
  await listen("apps-changed", async () => {
    adoptSnapshot(await invoke("snapshot"));
    renderNav();
    rerender();
  });
  await listen("catalog-changed", () => {
    if (state.catalog) loadCatalog();
  });
  if (welcomeDue()) showWelcome();

  if (!isMobile()) {
    state.managers = await invoke("managers_detect");
    renderNav();
    render();
    if (!state.snap.settings.checkOnOpen) return;
    // Warm the update counts for the sources pane, a few managers at a time.
    const queue = checkedManagers().map((m) => () => load(m.id, null, "outdated"));
    const worker = async () => { while (queue.length) await queue.shift()(); };
    await Promise.all([worker(), worker(), worker()]);
  }
}


// ── Discover ────────────────────────────────────────────────────────────────────────
// App lists (iokig's own, the curated ones, and any the user adds), with the best way to
// get each app here, what's installed already, and the launcher.
const OS_NAMES = { macos: "macOS", windows: "Windows", linux: "Linux", android: "Android", ios: "iPhone" };
const MGR_OF = (kind) => (kind === "brew" || kind === "formula" ? "brew" : ["release", "repo", "play", "appstore", "chrome", "web"].includes(kind) ? null : kind);
state.catalog = null; // { status, data, error }
state.have = {}; // app key → { via, version, path, appId, package }
state.discover = { list: null, q: "" };
const iconCache = new Map();
const OWN_ICONS = ["caffeinate-menubar", "pakyard", "rattleboard", "slotload", "third-eye", "tokenrunway", "undernotch"];

async function loadCatalog(force = false) {
  if (state.catalog?.status === "loading") return;
  state.catalog = { status: "loading", data: state.catalog?.data || [] };
  rerender();
  try {
    state.catalog = { status: "ok", data: await invoke("catalog_get", { force }) };
  } catch (e) {
    state.catalog = { status: "error", data: state.catalog.data, error: String(e) };
  }
  rerender();
  refreshHave();
}

let haveNow = null; // the look that's under way
const refreshHave = () => (haveNow ??= lookForApps().finally(() => (haveNow = null)));
async function lookForApps() {
  try {
    state.have = await invoke("catalog_status");
    // Keep launcher paths fresh: an app that moved is found again here.
    let moved = false;
    for (const it of state.snap.settings.launcher) {
      const h = state.have[it.key];
      if (h?.path && h.path !== it.path) {
        it.path = h.path;
        moved = true;
      }
    }
    if (moved) saveSettings();
  } catch {}
  rerender();
}

function allApps() {
  const out = [];
  for (const c of state.catalog?.data || []) for (const l of c.lists) for (const a of l.apps) out.push({ ...a, list: l, catalog: c });
  return out;
}

function appTile(a, path, size = 44) {
  const p = path || state.have[a.key]?.path;
  if (p && iconCache.get(p)) return `<img class="tile" src="${iconCache.get(p)}" alt="" style="width:${size}px;height:${size}px">`;
  if (p && !iconCache.has(p)) {
    iconCache.set(p, null);
    invoke("app_icon", { path: p }).then((ic) => {
      if (ic) {
        iconCache.set(p, ic);
        rerender();
      }
    });
  }
  // iokig's own icons come with Pakyard, so showing them asks nobody for anything.
  const own = a.catalog?.official && OWN_ICONS.includes(a.id) ? `apps/${a.id}.webp` : null;
  if (own) return `<img class="tile" src="${own}" alt="" style="width:${size}px;height:${size}px">`;
  if (a.icon) return `<img class="tile" src="${esc(a.icon)}" alt="" style="width:${size}px;height:${size}px" onerror="this.replaceWith(document.createElement('span'))">`;
  let h = 0;
  for (const ch of a.name) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  const hue = [24, 200, 140, 280, 340, 50, 170, 310, 100, 230][h % 10];
  const letters = a.name.replace(/[^A-Za-z0-9 ]/g, "").split(/\s+/).filter(Boolean).slice(0, 2).map((w) => w[0]).join("").toUpperCase() || "?";
  return `<span class="tile mono" style="--h:${hue};width:${size}px;height:${size}px;font-size:${Math.round(size / 3)}px">${esc(letters)}</span>`;
}

function osChips(a) {
  // An exported list only has repository links: which systems they're for isn't known.
  if (a.all.every((r) => r.kind === "repo")) return "";
  const here = state.snap.platform.os;
  return a.platforms.map((p) => `<span class="os${p === here ? " here" : ""}">${esc(OS_NAMES[p] || p)}</span>`).join("");
}

function routeVerb(r) {
  if (r.action === "link") return { play: "Get it on Google Play", appstore: "View in the App Store", chrome: "Add to Chrome", web: "Learn more", release: "Open the release" }[r.kind] || "Open";
  return `Install with ${r.label}`;
}

/// A list entry Pakyard only watches (`"options": { "trackOnly": true }`): it says "Track",
/// not "Install".
const onlyTracks = (a, r) => !!a.options?.trackOnly && (r.kind === "release" || r.kind === "repo");
const routeUrl = (r) => (r.kind === "repo" ? r.id : `https://github.com/${r.id}`);
const trackedRoute = (r) => state.snap.apps.find((x) => x.repo && `https://${x.repo.host}/${x.repo.path}`.toLowerCase() === routeUrl(r).toLowerCase());

function primaryFor(a) {
  const h = state.have[a.key];
  if (a.needs) return { label: `Needs ${a.needs}`, disabled: true };
  if (!a.supported) return { label: "Not for " + OS_NAMES[state.snap.platform.os], disabled: true };
  if ((h?.path || h?.package) && a.launcher) return { label: "Open", act: "open" };
  if (h?.via) return { label: "Installed", disabled: true };
  const r = a.routes.find((r) => r.available && r.action === "install") || a.routes.find((r) => r.action === "link");
  if (!r) {
    const need = a.routes.find((r) => r.action === "install");
    return need ? { label: `Needs ${need.label}`, act: "details" } : { label: "Details", act: "details" };
  }
  if (onlyTracks(a, r)) return trackedRoute(r) ? { label: "Tracked", disabled: true, hint: r.label } : { label: "Track", act: "install", route: r, hint: r.label };
  return r.action === "install" ? { label: "Install", act: "install", route: r, hint: r.label } : { label: routeVerb(r).replace(/ (on|in|to) .*/, ""), act: "link", route: r };
}

function renderDiscover() {
  const s = state.snap.settings;
  if (!state.catalog) loadCatalog();
  const cats = state.catalog?.data || [];
  const lists = cats.flatMap((c) => c.lists.map((l) => ({ ...l, catalog: c, ref: `${c.key}/${l.id}` })));
  if (!state.discover.list && lists.length) state.discover.list = lists[0].ref;
  const q = state.discover.q.trim().toLowerCase();
  const current = lists.find((l) => l.ref === state.discover.list) || lists[0];
  header("Discover", "Apps from iokig, and lists anyone can add to", [
    { label: "Refresh lists", icon: ICON_REFRESH, title: "Fetch the newest lists", onClick: () => loadCatalog(true) },
  ]);
  let pool = q ? allApps().filter((a) => `${a.name} ${a.description} ${a.id}`.toLowerCase().includes(q)) : (current?.apps || []).map((a) => ({ ...a, list: current, catalog: current.catalog }));
  // One card per app when searching every list.
  if (q) {
    const seen = new Set();
    pool = pool.filter((a) => !seen.has(a.id) && seen.add(a.id));
  }
  const hidden = pool.filter((a) => !a.supported).length;
  if (!s.discoverAll) pool = pool.filter((a) => a.supported);
  pool.sort((a, b) => Number(b.supported) - Number(a.supported));
  const errs = cats.filter((c) => c.error);
  const bar = `<div class="toolbar discover-bar">
      <input class="field" id="dq" placeholder="${phoneOn() ? "Search every list and F-Droid" : "Search every list"}" enterkeyhint="search" value="${esc(state.discover.q)}" autocomplete="off" spellcheck="false">
      <label class="check"><input type="checkbox" id="d-all" ${s.discoverAll ? "checked" : ""}> Show apps for other systems</label>
    </div>`;
  let html = `<div class="list-chips">${lists
      .map((l) => `<button class="lchip${!q && l.ref === current?.ref ? " active" : ""}" data-list="${esc(l.ref)}">${esc(l.name)}${l.catalog.official || l.catalog.name === l.name ? "" : ` <small>${esc(l.catalog.name)}</small>`}</button>`)
      .join("")}<button class="lchip add" id="d-addlist" title="Add a list of apps to browse here">+ Add a list</button></div>`;
  if (!cats.length && state.catalog?.status === "loading") html += `<div class="loading">${spinner} Getting the lists…</div>`;
  else if (!cats.length) html += `<div class="empty"><h3>No app lists turned on</h3><p>Turn Pakyard's lists back on, or add your own, in Settings.</p><button class="btn" data-nav-settings>Settings</button></div>`;
  else {
    if (current && !q) html += `<p class="meta list-about">${esc(current.description)}${current.catalog.official ? ` · <a href="#" data-href="https://github.com/slastrina/pakyard/tree/main/catalog">Suggest an app</a>` : `${current.description ? " · " : ""}${current.apps.length} app${current.apps.length === 1 ? "" : "s"} · <a href="#" data-remove-cat="${esc(current.catalog.url)}">Remove this list</a>`}</p>`;
    html += `<div class="cards">${pool.map(card).join("")}</div>`;
    if (!pool.length && !(q && phoneOn())) html += `<div class="empty"><p>${q ? `Nothing matches “${esc(q)}”.` : "Nothing in this list runs here."}</p></div>`;
    if (!s.discoverAll && hidden) html += `<p class="meta" style="margin-top:12px">${hidden} more for other systems: <a href="#" id="d-show-all">show them</a>.</p>`;
  }
  if (q && phoneOn()) html += fdroidSection();
  for (const c of errs) html += `<p class="meta warn-line">${esc(c.name)}: ${esc(c.error)}${c.fetchedAt ? " (showing the last copy)" : ""}${c.official ? "" : ` · <a href="#" data-remove-cat="${esc(c.url)}">Remove</a>`}</p>`;
  const el = $("#content");
  // The search box stays put while the results under it change: rebuilding it on each letter
  // drops fast typing, and restarts a phone keyboard's word.
  if ($("#dq", el) && $("#d-rest", el)) {
    $("#d-rest", el).innerHTML = html;
    $("#d-all", el).checked = s.discoverAll;
    if ($("#dq", el).value !== state.discover.q) $("#dq", el).value = state.discover.q;
  } else el.innerHTML = `${bar}<div id="d-rest">${html}</div>`;
  const dq = $("#dq", el);
  dq.oninput = (e) => {
    state.discover.q = e.target.value;
    rerender();
  };
  dq.onkeydown = (e) => { if (e.key === "Enter" && phoneOn()) { dq.blur(); searchFdroid(); } };
  wireFdroid(el);
  $("#d-all", el).onchange = (e) => {
    s.discoverAll = e.target.checked;
    saveSettings();
    rerender();
  };
  const sa = $("#d-show-all", el);
  if (sa) sa.onclick = (e) => { e.preventDefault(); s.discoverAll = true; saveSettings(); rerender(); };
  for (const b of el.querySelectorAll("[data-list]")) b.onclick = () => { state.discover.list = b.dataset.list; state.discover.q = ""; render(); };
  $("#d-addlist", el).onclick = addCatalog;
  for (const l of el.querySelectorAll("[data-remove-cat]")) l.onclick = (e) => { e.preventDefault(); removeCatalog(l.dataset.removeCat); };
  el.querySelector("[data-nav-settings]")?.addEventListener("click", () => go({ kind: "settings" }));
  wireCards(el, pool);
}

// ── F-Droid, from Discover's search (Android) ───────────────────────────────────────
// Typing only filters Pakyard's lists: F-Droid is asked when its button (or Enter) is tapped.
state.fd = null; // { q, status, apps, error }

async function searchFdroid() {
  const q = state.discover.q.trim();
  if (q.length < 2 || (state.fd?.q === q && state.fd.status !== "error")) return;
  const run = (state.fd = { q, status: "loading", apps: [] });
  rerender();
  try {
    run.apps = await invoke("fdroid_search", { q });
    run.status = "ok";
  } catch (e) {
    run.status = "error";
    run.error = String(e);
  }
  rerender();
}

/// The tracked app for an F-Droid package: from F-Droid itself, or followed somewhere else.
const trackedPackage = (pkg) => state.snap.apps.find((a) => (a.repo.kind === "fdroid" && a.repo.path === pkg) || a.options.androidPackage === pkg);

function fdroidSection() {
  const q = state.discover.q.trim();
  const f = state.fd?.q === q ? state.fd : null;
  const head = `<div class="section-head"><h2>On F-Droid${f?.status === "ok" ? ` <span class="count">${f.apps.length}</span>` : ""}</h2></div>`;
  let body;
  if (!f) body = `<button class="btn" id="fd-go" ${q.length < 2 ? "disabled" : ""}>Search F-Droid for “${esc(q)}”</button>`;
  else if (f.status === "loading") body = `<div class="loading">${spinner} Searching F-Droid…</div>`;
  else if (f.status === "error") body = `<div class="notice bad selectable">${esc(f.error)}</div><button class="btn" id="fd-go">Try again</button>`;
  else if (!f.apps.length) body = `<p class="meta">Nothing on F-Droid matches “${esc(q)}”.</p>`;
  else
    body = `<div class="cards">${f.apps
      .map((a) => {
        const t = trackedPackage(a.package);
        const working = state.progress.get(t?.id) || state.fdBusy.has(a.package);
        const [label, primary] = working ? [`${spinner} Installing…`, false] : t?.updateAvailable ? ["Update", true] : t?.installedVersion ? ["Open", true] : ["Install", true];
        return `<div class="dcard" data-fd="${esc(a.package)}">
          <div class="dtop">${appTile({ key: `fd:${a.package}`, name: a.name, icon: a.icon })}<div class="dname"><b>${esc(a.name)}</b><div class="meta">${esc(a.package)}</div></div></div>
          <p class="ddesc">${esc(a.summary)}</p>
          <div class="dfoot">${t?.installedVersion ? `<span class="have">● Installed · ${esc(t.installedVersion)}</span>` : ""}<span class="grow"></span>
            <button class="btn small ghost" data-fd-page>Details</button>
            <button class="btn small${primary ? " primary" : ""}" data-fd-act ${working ? "disabled" : ""}>${label}</button></div>
        </div>`;
      })
      .join("")}</div>`;
  return `<div class="section fd-section">${head}${body}</div>`;
}

state.fdBusy = new Set();

function wireFdroid(root) {
  if ($("#fd-go", root)) $("#fd-go", root).onclick = searchFdroid;
  for (const c of root.querySelectorAll("[data-fd]")) {
    const a = state.fd.apps.find((x) => x.package === c.dataset.fd);
    c.querySelector("[data-fd-page]").onclick = () => invoke("open_url", { url: a.url }).catch((e) => toast(String(e), true));
    c.querySelector("[data-fd-act]").onclick = () => fdroidAct(a);
  }
}

/// Open, update or install an app found on F-Droid. Installing tracks it, so it stays current.
async function fdroidAct(a) {
  let t = trackedPackage(a.package);
  if (t?.installedVersion && !t.updateAvailable) {
    return invoke("app_open", { path: null, names: [a.name], package: a.package }).catch((e) => toast(String(e), true));
  }
  state.fdBusy.add(a.package);
  rerender();
  try {
    if (!t) {
      t = await invoke("app_add", { app: { url: a.url, name: a.name, installedVersion: null, options: { prereleases: false, assetFilter: null, androidPackage: a.package, trackOnly: false } } });
      replaceApp(t);
      state.phone = null; // "On this phone" lists it no more
      renderNav();
      if (t.installedVersion && !t.updateAvailable) return toast(`${a.name} is on this phone already: Pakyard tracks it now`);
    }
    await installApp(t.id);
  } catch (e) {
    toast(`${a.name}: ${e}`, true);
  } finally {
    state.fdBusy.delete(a.package);
    rerender();
  }
}

function card(a) {
  const h = state.have[a.key];
  const p = primaryFor(a);
  const pinned = state.snap.settings.launcher.some((x) => x.key === a.key);
  const status = h?.via
    ? `<span class="have">● ${h.via === "release" ? "Installed" : `Installed with ${esc(a.routes.find((r) => r.kind === h.via)?.label || h.via)}`}${h.version ? ` · ${esc(String(h.version).split(",")[0])}` : ""}</span>`
    : h?.path
      ? `<span class="have">● On this ${isMobile() ? "device" : "computer"}</span>`
      : a.supported && p.hint
        ? `<span class="via">via ${esc(p.hint)}</span>`
        : "";
  const working = state.discoverBusy.get(a.key);
  const busyNow = working || (p.route && MGR_OF(p.route.kind) && busy(MGR_OF(p.route.kind), null, p.route.id));
  return `<div class="dcard${a.supported ? "" : " other"}" data-key="${esc(a.key)}">
    <div class="dtop">${appTile(a)}<div class="dname"><b>${esc(a.name)}</b><div class="oses">${osChips(a)}</div></div>
      ${a.launcher && (h?.path || h?.package) ? `<button class="pin${pinned ? " on" : ""}" data-pin title="${pinned ? "In your launcher" : "Add to your launcher"}" aria-label="Launcher">★</button>` : ""}</div>
    <p class="ddesc">${esc(a.description)}</p>
    <div class="dfoot">${status}<span class="grow"></span>
      <button class="btn small ghost" data-details>Details</button>
      <button class="btn small${p.act === "open" || p.act === "install" ? " primary" : ""}" data-primary ${p.disabled || busyNow ? "disabled" : ""}>${busyNow ? `${spinner} ${esc(working || "Working…")}` : esc(p.label)}</button></div>
  </div>`;
}

function wireCards(root, pool) {
  for (const c of root.querySelectorAll(".dcard")) {
    const a = pool.find((x) => x.key === c.dataset.key);
    if (!a) continue;
    c.querySelector("[data-details]").onclick = () => appDetailsDiscover(a);
    c.querySelector("[data-primary]").onclick = () => doPrimary(a);
    const pin = c.querySelector("[data-pin]");
    if (pin) pin.onclick = () => togglePin(a);
  }
  for (const l of root.querySelectorAll("[data-href]")) l.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: l.dataset.href }); };
}

async function doPrimary(a) {
  const p = primaryFor(a);
  if (p.act === "open") return openDiscover(a);
  if (p.act === "install") return installRoute(a, p.route);
  if (p.act === "link") return invoke("open_url", { url: p.route.url });
  return appDetailsDiscover(a);
}

async function openDiscover(a) {
  const h = state.have[a.key] || {};
  try {
    await invoke("app_open", { path: h.path || null, names: [a.name, a.id], package: h.package || null });
  } catch (e) {
    toast(String(e), true);
  }
}

/// The package a Discover route installs, for its package manager.
const routePkg = (a, r) => ({ id: r.id, name: a.name, version: null, latest: null, description: null, kind: r.kind === "brew" ? "cask" : r.kind === "formula" ? "formula" : null });

/// Discover apps being installed or removed: their buttons stay locked until the list of
/// what's installed has caught up.
state.discoverBusy = new Map(); // key → "Installing…" | "Removing…"
async function discoverWork(a, label, work) {
  if (state.discoverBusy.has(a.key)) return;
  state.discoverBusy.set(a.key, label);
  rerender();
  try {
    await work();
    await refreshHave();
  } finally {
    state.discoverBusy.delete(a.key);
    rerender();
  }
}

function installRoute(a, r) {
  if (r.action === "link") return invoke("open_url", { url: r.url });
  return discoverWork(a, onlyTracks(a, r) ? "Adding…" : "Installing…", () => installRouteNow(a, r));
}

async function installRouteNow(a, r) {
  if (r.kind === "release" || r.kind === "repo") {
    const url = routeUrl(r);
    let tracked = trackedRoute(r);
    if (!tracked) {
      try {
        tracked = await invoke("app_add", { app: { url, name: a.name, installedVersion: null, options: a.options || { prereleases: false, assetFilter: null, androidPackage: null, trackOnly: false } } });
        state.snap.apps.push(tracked);
        renderNav();
      } catch (e) {
        return toast(String(e), true);
      }
    }
    if (tracked.options?.trackOnly) return toast(`${a.name} is tracked: Pakyard tells you about new versions`);
    return installApp(tracked.id);
  }
  await runTask({ manager: MGR_OF(r.kind), dir: null, action: "install", pkg: routePkg(a, r), title: `Installing ${a.name} (${r.label})` });
}

/// Uninstall a Discover app through whatever installed it.
function uninstallDiscover(a) {
  const h = state.have[a.key] || {};
  return discoverWork(a, "Removing…", async () => {
    if (h.via === "release") {
      const t = state.snap.apps.find((x) => x.id === h.appId);
      if (t) await uninstallTracked(t);
      return;
    }
    const r = a.routes.find((x) => x.kind === h.via);
    const manager = r && MGR_OF(r.kind);
    if (manager) {
      const m = mgrMeta(manager);
      if (!(await confirmBox(`Uninstall ${a.name}?`, `${esc(m?.name || manager)} will remove it.`, "Uninstall"))) return;
      await runTask({ manager, dir: null, action: "uninstall", pkg: routePkg(a, r), title: `Removing ${a.name} (${r.label})` });
      return;
    }
    if (h.path && h.exact && !isMobile()) {
      if (!(await confirmBox(`Move ${a.name} to the Trash?`, `It wasn't installed through Pakyard or a package manager, so Pakyard moves <code>${esc(h.path)}</code> to the Trash. You can put it back from there.`, "Move to Trash"))) return;
      try {
        await invoke("app_trash", { path: h.path });
        toast(`${a.name} is in the Trash`);
      } catch (e) {
        toast(String(e), true);
      }
    }
  });
}

/// Pakyard can remove it here: through what installed it, or (macOS) an app found on disk.
function canUninstall(a) {
  const h = state.have[a.key];
  if (!h) return false;
  if (h.via === "release") return !!h.appId;
  if (h.via && MGR_OF(h.via)) return true;
  // Only an app named exactly like this one: a near name could be a different app.
  return !h.via && !!h.path && !!h.exact && state.snap.platform.os === "macos" && /\.app$/.test(h.path);
}

async function appDetailsDiscover(a) {
  const here = state.snap.platform.os;
  const h = state.have[a.key];
  const pinned = state.snap.settings.launcher.find((x) => x.key === a.key);
  const working = state.discoverBusy.get(a.key);
  // Installed already: that source can remove it, the others wait until it's gone.
  const installed = !!(h?.via || h?.path);
  const rows = a.routes
    .map((r, i) => {
      const mgr = MGR_OF(r.kind) ? mgrMeta(MGR_OF(r.kind)) : null;
      const mine = h?.via === r.kind || (h?.via === "release" && r.kind === "repo");
      const right = working
        ? `<button class="btn small" disabled>${spinner} ${esc(working)}</button>`
        : mine && canUninstall(a)
          ? `<span class="tag good">installed</span> <button class="btn small ghost danger" data-uninstall>Uninstall</button>`
          : mine
            ? `<span class="tag good">installed</span>`
            : installed && r.action === "install"
              ? `<button class="btn small" disabled title="${esc(a.name)} is already installed${h.via ? "" : " on this computer"}: uninstall it first to switch">Install</button>`
              : !r.available
        ? `<span class="meta">${esc(mgr?.name || r.label)} isn't installed</span>${mgr && bootstrapFor(mgr.id) ? ` <button class="btn small ghost" data-boot="${esc(mgr.id)}">Install ${esc(mgr.name)}</button>` : mgr?.homepage ? ` <button class="btn small ghost" data-get="${esc(mgr.homepage)}">Get it</button>` : ""}`
        : onlyTracks(a, r) && trackedRoute(r)
          ? `<span class="tag good">Tracked</span>`
          : `<button class="btn small${i === 0 ? " primary" : ""}" data-route="${i}">${esc(onlyTracks(a, r) ? "Track" : r.action === "install" ? "Install" : routeVerb(r))}</button>`;
      return `<div class="route${mine ? " mine" : ""}"><div><b>${esc(r.label)}</b><small>${esc(r.kind === "web" || r.kind === "appstore" ? r.url.replace(/^https:\/\//, "") : r.id)}</small></div>${right}</div>`;
    })
    .join("");
  // From its releases, so any of them can be installed.
  const tracked = h?.via === "release" ? a.routes.filter((r) => r.kind === "release" || r.kind === "repo").map(trackedRoute).find(Boolean) : null;
  const elsewhere = a.all.filter((r) => !r.platforms.includes(here) && r.kind !== "web");
  const body = `<div class="ddetail">
      <div class="dtop">${appTile(a, null, 56)}<div class="dname"><b>${esc(a.name)}</b><div class="oses">${osChips(a)}</div></div></div>
      <p>${esc(a.description)}</p>
      ${h?.via ? `<p class="have">● Installed${h.via !== "release" ? ` with ${esc(a.routes.find((r) => r.kind === h.via)?.label || h.via)}` : " from its releases"}${h.version ? ` · ${esc(h.version)}` : ""}${h.path ? ` · <span class="selectable">${esc(h.path)}</span>` : ""}</p>` : ""}
      ${tracked && canPickVersion(tracked) ? `<p><button class="btn small" data-versions>Install another version…</button></p>` : ""}
      ${!h?.via && h?.path && canUninstall(a) ? `<p class="meta">Found on this computer, not installed through Pakyard or a package manager. <button class="link" data-uninstall>Move it to the Trash</button> to install it from a source below.</p>` : ""}
      ${rows ? `<h4>${installed ? "Sources" : `Get it on ${esc(OS_NAMES[here])}`}</h4><div class="routes">${rows}</div>` : `<p class="meta">Not available for ${esc(OS_NAMES[here])}.</p>`}
      ${elsewhere.length ? `<h4>On other systems</h4><div class="routes">${elsewhere.map((r) => `<div class="route"><div><b>${esc(r.label)}</b><small>${esc(r.platforms.map((p) => OS_NAMES[p] || p).join(", "))}</small></div>${r.url ? `<button class="btn small ghost" data-url="${esc(r.url)}">Open</button>` : ""}</div>`).join("")}</div>` : ""}
      ${a.launcher && (h?.path || h?.package) ? `<h4>Launcher</h4><label class="check"><input type="checkbox" id="dd-pin" ${pinned ? "checked" : ""}> In your launcher</label>
        ${isMobile() ? "" : `<label class="check"><input type="checkbox" id="dd-menu" ${pinned?.menu ? "checked" : ""} ${pinned ? "" : "disabled"}> Show in the menu bar</label>`}` : ""}
    </div>`;
  const v = modal({
    title: a.name,
    sub: `${esc(a.list.name)}${a.catalog.official || a.catalog.name === a.list.name ? "" : ` · ${esc(a.catalog.name)}`}`,
    body,
    actions: [
      ...(a.homepage ? [{ label: "Website", value: "home", kind: "ghost" }] : []),
      ...(h?.path || h?.package ? [{ label: "Open", value: "open", kind: "" }] : []),
      { label: "Close", value: "close", kind: "primary" },
    ],
  });
  const dlg = $("#modal");
  for (const b of dlg.querySelectorAll("[data-route]")) b.onclick = () => { dlg.close(); installRoute(a, a.routes[Number(b.dataset.route)]); };
  for (const b of dlg.querySelectorAll("[data-uninstall]")) b.onclick = () => { dlg.close(); uninstallDiscover(a); };
  for (const b of dlg.querySelectorAll("[data-versions]")) b.onclick = () => { dlg.close(); pickVersion(tracked); };
  for (const b of dlg.querySelectorAll("[data-get]")) b.onclick = () => invoke("open_url", { url: b.dataset.get });
  for (const b of dlg.querySelectorAll("[data-boot]")) b.onclick = () => { dlg.close(); installManager(b.dataset.boot); };
  for (const b of dlg.querySelectorAll("[data-url]")) b.onclick = () => invoke("open_url", { url: b.dataset.url });
  const pin = $("#dd-pin", dlg);
  if (pin) pin.onchange = async () => { await togglePin(a, pin.checked); const m = $("#dd-menu", dlg); if (m) { m.disabled = !pin.checked; m.checked = false; } };
  const menu = $("#dd-menu", dlg);
  if (menu) menu.onchange = () => setMenu(a.key, menu.checked);
  const r = await v;
  if (r === "home") invoke("open_url", { url: a.homepage });
  if (r === "open") openDiscover(a);
}

async function togglePin(a, on) {
  const L = state.snap.settings.launcher;
  const i = L.findIndex((x) => x.key === a.key);
  if (on === undefined) on = i < 0;
  if (on && i < 0) {
    const h = state.have[a.key] || {};
    L.push({ key: a.key, name: a.name, path: h.path || null, names: [a.id], package: h.package || null, menu: false });
    toast(`${a.name} is in your launcher`);
  } else if (!on && i >= 0) L.splice(i, 1);
  await saveSettings();
  renderNav();
  rerender();
}

async function setMenu(key, on) {
  const it = state.snap.settings.launcher.find((x) => x.key === key);
  if (!it) return;
  it.menu = on;
  if (on && !state.snap.settings.trayApps) {
    state.snap.settings.trayApps = true;
    toast("Your menu bar apps are on: turn them off in Settings");
  }
  await saveSettings();
  rerender();
}

/// Import apps to track (Apps from releases → Import) from a link, a file or pasted links;
/// merges over the current list. Discover's "Add a list" only ever adds a list to browse.
async function importTracked() {
  const v = await modal({
    title: "Import apps to track",
    sub: "A Pakyard export, another Android app updater's export, a JSON list of apps with a <code>url</code>, or repository links one per line. New apps are added and ones you already track are filled in: nothing is removed.",
    body: `<div class="form-grid"><label>Link to the file<input class="field" id="imp-url" placeholder="https://…/apps.json" spellcheck="false" autocomplete="off" inputmode="url"></label><p class="meta">Or choose a file you've saved or exported.</p></div>`,
    actions: [
      { label: "From a file…", value: "file", kind: "ghost" },
      { label: "Paste links…", value: "paste", kind: "ghost" },
      { label: "Cancel", value: null, kind: "ghost" },
      { label: "Import", kind: "primary", value: (d) => $("#imp-url", d).value.trim() || null },
    ],
  });
  if (!v) return;
  if (v === "file") return importFile();
  if (v === "paste") return importList();
  try {
    toast("Importing…");
    afterImport(await invoke("import_url", { url: v }));
  } catch (e) {
    toast(String(e), true);
  }
}

const CATALOG_DOCS = "https://github.com/slastrina/pakyard/blob/main/catalog/README.md";

async function addCatalog() {
  const v = await modal({
    title: "Add an app list",
    sub: "A GitHub repository with a <code>catalog/index.json</code> (owner/repo), an https:// link to a list, or a file or folder. An exported app list (Pakyard's, another updater's, or repository links) works too. It gets its own tab in Discover: nothing is installed or tracked until you choose it, and you can remove it any time.",
    body: `<div class="form-grid"><label>Where is it?<input class="field" id="cat-in" placeholder="someone/app-lists" spellcheck="false" autocomplete="off"></label><p class="meta" id="cat-msg"></p></div>
      <details class="howto"><summary>Make your own list</summary>
        <ol>
          <li>Make a repository (or a folder, or any web server) with an <code>index.json</code> naming your lists, and a JSON file for each list: an app's name, a line about it, and where to get it (<code>brew</code>, <code>winget</code>, <code>flatpak</code>, <code>release</code> for <code>owner/repo</code>, <code>play</code>…).</li>
          <li>Copy the layout of Pakyard's own lists: <a href="#" data-href="${CATALOG_DOCS}#your-own-lists">how lists are written</a>.</li>
          <li>Add it here as <code>owner/repo</code>: Pakyard looks for <code>catalog/index.json</code> or <code>index.json</code>. Anyone you share it with can do the same.</li>
        </ol>
      </details>
      <details class="howto"><summary>Add an app to the lists everyone sees</summary>
        <p>The lists in Discover live in Pakyard's repository on GitHub. Add an entry to the list it belongs in, check it with <code>python3 catalog/check.py --online</code>, and open a pull request. Once it's merged, everyone gets it within a day, without a new release.</p>
        <p><a href="#" data-href="${CATALOG_DOCS}#suggest-an-app">How to suggest an app</a> · <a href="#" data-href="https://github.com/slastrina/pakyard/tree/main/catalog/lists">The lists</a> · <a href="#" data-href="https://github.com/slastrina/pakyard/issues/new?title=Suggest%20an%20app">Suggest one in an issue instead</a></p>
      </details>`,
    onOpen: (dlg) => {
      for (const l of dlg.querySelectorAll("[data-href]")) l.onclick = (e) => { e.preventDefault(); invoke("open_url", { url: l.dataset.href }).catch((er) => toast(String(er), true)); };
    },
    actions: [
      { label: "File…", value: "file", kind: "ghost" },
      ...(isMobile() ? [] : [{ label: "Folder…", value: "folder", kind: "ghost" }]),
      { label: "Cancel", value: "cancel", kind: "ghost" },
      { label: "Add", kind: "primary", value: (d) => $("#cat-in", d).value.trim() },
    ],
  });
  let input = v;
  if (v === "folder") {
    input = await dialog.open({ directory: true, multiple: false, title: "Choose the folder with index.json" }).catch(() => null);
  }
  if (v === "file") {
    input = await dialog.open({ multiple: false, filters: [{ name: "Lists", extensions: ["json", "txt"] }] }).catch(() => null);
  }
  if (!input || input === "cancel") return;
  try {
    if (v === "file") input = await invoke("catalog_save_file", { path: input });
    const r = await invoke("catalog_probe", { input });
    const s = state.snap.settings;
    if (!s.catalogs.includes(input)) s.catalogs.push(input);
    await saveSettings();
    toast(`Added ${r.name}: ${r.apps} app${r.apps === 1 ? "" : "s"}`);
    await loadCatalog(true);
    // Show the new list.
    const c = state.catalog.data.find((x) => x.url === input);
    if (c?.lists.length) {
      state.discover.list = `${c.key}/${c.lists[0].id}`;
      state.discover.q = "";
      rerender();
    }
  } catch (e) {
    toast(String(e), true);
  }
}

/// Take a list the user added out of Discover. Apps installed from it stay.
async function removeCatalog(url) {
  const c = state.catalog?.data.find((x) => x.url === url);
  const many = c?.lists.length > 1 ? ` It has ${c.lists.length} lists, and they all go: ${esc(c.lists.map((l) => l.name).join(", "))}.` : "";
  if (!(await confirmBox(`Remove ${c?.name || url}?`, `It goes from Discover.${many} Apps you installed from it stay installed and tracked.`, "Remove"))) return;
  const s = state.snap.settings;
  s.catalogs = s.catalogs.filter((x) => x.trim() !== url);
  try {
    await saveSettings();
    await invoke("catalog_forget", { input: url });
  } catch (e) {
    toast(String(e), true);
  }
  if (c && state.discover.list?.startsWith(`${c.key}/`)) state.discover.list = null;
  if (c) state.catalog.data = state.catalog.data.filter((x) => x !== c);
  renderNav();
  rerender();
  loadCatalog();
}

// ── On this phone (Android) ─────────────────────────────────────────────────────────
// Apps installed some other way, and how Pakyard could keep them current. Opening the page
// sends nothing anywhere: F-Droid is only asked about an app when its button is tapped.
function phoneOn() { return isMobile() && state.snap.edition !== "store"; }
state.phone = null; // { status, apps, error }
state.phoneFound = new Map(); // package → "busy" | [{ url, label }]

async function loadPhone() {
  state.phone = { status: "loading", apps: state.phone?.apps || [] };
  rerender();
  try {
    state.phone = { status: "ok", apps: await invoke("phone_apps") };
  } catch (e) {
    state.phone = { status: "error", apps: [], error: String(e) };
  }
  rerender();
}

function renderPhone() {
  if (!state.phone) loadPhone();
  const p = state.phone;
  header("On this phone", "Apps you installed some other way", [{ label: "Refresh", icon: ICON_REFRESH, onClick: loadPhone }]);
  const c = $("#content");
  if (p.status === "error") return void (c.innerHTML = `<div class="notice bad selectable">${esc(p.error)}</div>`);
  if (!p.apps.length && p.status === "loading") return void (c.innerHTML = `<div class="loading">${spinner} Reading this phone's apps…</div>`);
  const left = p.apps.filter((a) => !a.tracked).sort((a, b) => a.label.localeCompare(b.label));
  const fdroid = left.filter((a) => a.from === "fdroid");
  const known = left.filter((a) => a.from === "other" && a.known);
  const other = left.filter((a) => a.from === "other" && !a.known);
  const play = left.filter((a) => a.from === "play");
  const row = (a) => {
    const f = state.phoneFound.get(a.packageName);
    let act;
    if (f === "busy") act = `<button class="btn small" disabled>${spinner}</button>`;
    else if (f && !f.length) act = '<span class="tag">not found</span>';
    else if (f || a.known || a.from === "fdroid") act = `<button class="btn small primary" data-ph-track="${esc(a.packageName)}">Track</button>`;
    else act = `<button class="btn small" data-ph-find="${esc(a.packageName)}">Find</button>`;
    const where = Array.isArray(f) && f.length ? ` · ${esc(f[0].label)}` : a.known ? ` · ${esc(a.known.replace("https://", ""))}` : "";
    return `<div class="row two-col"><div style="min-width:0"><div class="name">${esc(a.label)}</div><div class="meta">${esc(a.versionName)}${where || ` · ${esc(a.packageName)}`}</div></div><div class="actions">${act}</div></div>`;
  };
  const section = (title, list, about, button = "") => list.length
    ? `<div class="section"><div class="section-head"><h2>${title} <span class="count">${list.length}</span></h2>${button}</div><p class="meta">${about}</p><div class="list">${list.map(row).join("")}</div></div>`
    : "";
  c.innerHTML =
    (play.length
      ? `<div class="section"><div class="section-head"><h2>Google Play <span class="count">${play.length}</span></h2><button class="btn small" id="ph-play">Open Play updates</button></div><p class="meta">Android lets only Play see and install these updates, so Pakyard can take you there but can't count them.</p></div>`
      : "") +
    section("From F-Droid", fdroid, "Track one and Pakyard checks and installs its updates, straight from F-Droid or IzzyOnDroid.", fdroid.length > 1 ? `<button class="btn small" data-ph-all="fdroid">Track all</button>` : "") +
    section("In Pakyard's lists", known, "Pakyard knows where these publish their releases.", known.length > 1 ? `<button class="btn small" data-ph-all="known">Track all</button>` : "") +
    section("Installed by hand", other, "Find asks F-Droid and IzzyOnDroid about that app's package name, to see where it publishes. Not there? Add its repository link under Apps from releases.") +
    (left.length ? "" : `<div class="empty"><h3>Nothing left to add</h3><p>Every app on this phone is one Pakyard tracks already, or part of the system.</p></div>`);
  const by = (name) => p.apps.find((a) => a.packageName === name);
  if ($("#ph-play")) $("#ph-play").onclick = () => invoke("play_open", { package: null }).catch((e) => toast(String(e), true));
  for (const b of c.querySelectorAll("[data-ph-find]")) b.onclick = () => findPhone(by(b.dataset.phFind));
  for (const b of c.querySelectorAll("[data-ph-track]")) b.onclick = () => trackPhone(by(b.dataset.phTrack));
  for (const b of c.querySelectorAll("[data-ph-all]")) b.onclick = async () => {
    let n = 0;
    for (const a of b.dataset.phAll === "known" ? known : fdroid) if (await trackPhone(a, true)) n++;
    toast(`Tracking ${plural(n, "more app")}`);
  };
}

/// Where an app publishes, likeliest first. Says so when nowhere does.
async function findPhone(a) {
  if (Array.isArray(state.phoneFound.get(a.packageName))) return state.phoneFound.get(a.packageName);
  state.phoneFound.set(a.packageName, "busy");
  rerender();
  try {
    const found = await invoke("phone_find", { package: a.packageName, versionCode: a.versionCode, from: a.from });
    state.phoneFound.set(a.packageName, found);
    if (!found.length) toast(`${a.label} isn't on F-Droid or IzzyOnDroid`);
    rerender();
    return found;
  } catch (e) {
    state.phoneFound.delete(a.packageName);
    toast(String(e), true);
    rerender();
    return [];
  }
}

/// Track an installed app from where it publishes, asking which when there's a choice (`quiet`
/// takes the likeliest). True when it's tracked.
async function trackPhone(a, quiet = false) {
  let url = a.known;
  if (!url) {
    const found = await findPhone(a);
    if (!found.length) return false;
    url = found[0].url;
    if (found.length > 1 && !quiet && a.from !== "fdroid") {
      url = await modal({
        title: `Track ${a.label} from`,
        sub: "Android only takes an update signed by whoever signed the copy you have. The first is the likeliest; if it's wrong, Pakyard says so before anything changes.",
        body: `<div class="choices">${found.map((f, i) => `<button class="choice" data-from="${i}"><b>${esc(f.label)}</b><span>${esc(f.url.replace("https://", ""))}</span></button>`).join("")}</div>`,
        actions: [{ label: "Cancel", value: null, kind: "ghost" }],
        onOpen: (dlg, finish) => {
          for (const b of dlg.querySelectorAll("[data-from]")) b.onclick = () => finish(found[b.dataset.from].url);
        },
      });
      if (!url) return false;
    }
  }
  try {
    replaceApp(await invoke("app_add", { app: { url, name: a.label, installedVersion: a.versionName, options: { prereleases: false, assetFilter: null, androidPackage: a.packageName, trackOnly: false } } }));
    a.tracked = true;
    if (!quiet) toast(`Tracking ${a.label}`);
    renderNav();
    rerender();
    return true;
  } catch (e) {
    toast(`${a.label}: ${e}`, true);
    return false;
  }
}

// ── History ─────────────────────────────────────────────────────────────────────────
async function loadHistory() {
  state.history = await invoke("history_get").catch(() => []);
  rerender();
}

function renderHistory() {
  const fresh = state.historyFor !== state.view;
  if (fresh) { state.historyFor = state.view; loadHistory(); }
  const all = state.history || [];
  const failed = all.filter((e) => !e.ok).length;
  header("History", all.length ? `${plural(all.length, "change")}${failed ? ` · ${failed} didn't work` : ""}` : "What Pakyard installed, updated and removed", [
    { label: "Refresh", icon: ICON_REFRESH, onClick: loadHistory },
    ...(all.length ? [{ label: "Clear…", kind: "ghost", onClick: clearHistory }] : []),
  ]);
  const f = state.filter.toLowerCase();
  const only = state.historyFailed;
  const list = all.filter((e) => (!only || !e.ok) && (!f || `${e.name} ${e.id} ${sourceName(e)}`.toLowerCase().includes(f)));
  const seen = new Set(); // the newest change to each thing is the one that can be undone
  const word = { install: "Installed", update: "Updated", back: "Went back", uninstall: "Removed" };
  let day = "";
  let html = all.length ? `<div class="toolbar"><input class="field" id="filter" placeholder="Filter the history" value="${esc(state.filter)}" autocomplete="off" spellcheck="false"><label class="check"><input type="checkbox" id="hist-failed" ${only ? "checked" : ""}> Only what failed</label></div>` : "";
  const rows = list.slice(0, 300).map((e) => {
    const k = `${e.source}|${e.dir || ""}|${e.id}`;
    const newest = !seen.has(k);
    seen.add(k);
    const d = dayName(e.at);
    const head = d === day ? "" : `${day ? "</div>" : ""}<h2 class="hist-day">${esc(d)}</h2><div class="list">`;
    day = d;
    const time = new Date(e.at * 1000).toLocaleTimeString(locale(), { hour: "numeric", minute: "2-digit" });
    const by = { pls: "pls", agent: "an agent", auto: "by itself" }[e.by];
    const undo = newest && e.ok && undoFor(e);
    return `${head}<div class="row hist-row">
      <div><div class="name">${esc(e.name)}${e.ok ? "" : '<span class="tag bad">failed</span>'}</div>
        <div class="meta">${e.ok ? word[e.action] || esc(e.action) : { install: "Installing", update: "Updating", back: "Going back", uninstall: "Removing" }[e.action]} · ${esc(sourceName(e))}${by ? ` · ${by}` : ""} · ${esc(time)}</div>
        ${e.note ? `<div class="meta selectable${e.ok ? "" : " error-text"}">${esc(e.note)}</div>` : ""}</div>
      ${verCell(e.from, e.to, !!e.from && !!e.to)}
      <div class="actions">${undo ? `<button class="btn small ghost" data-undo='${esc(JSON.stringify(undo))}'>Go back</button>` : ""}</div></div>`;
  });
  html += rows.length ? rows.join("") + "</div>" : `<div class="empty"><h3>${all.length ? "Nothing matches" : "Nothing yet"}</h3><p>${all.length ? "" : "Every install, update and removal shows up here from now on, with what went wrong when something fails. It stays on this device."}</p></div>`;
  const c = $("#content");
  c.innerHTML = html;
  if ($("#filter", c)) $("#filter", c).oninput = (e) => { state.filter = e.target.value; rerender(); };
  if ($("#hist-failed", c)) $("#hist-failed", c).onchange = (e) => { state.historyFailed = e.target.checked; rerender(); };
  for (const b of c.querySelectorAll("[data-undo]")) b.onclick = () => undoChange(JSON.parse(b.dataset.undo));
}

const sourceName = (e) => (e.source === "app" ? "release" : `${mgrMeta(e.source)?.name || e.source}${e.dir ? ` · ${e.dir.split(/[\\/]/).pop()}` : ""}`);

function dayName(at) {
  const d = new Date(at * 1000);
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 86400000);
  return days === 0 ? "Today" : days === 1 ? "Yesterday" : d.toLocaleDateString(locale(), { weekday: "long", day: "numeric", month: "long" });
}

/// What going back from this change would do, if it can be done.
function undoFor(e) {
  if (e.action !== "update" || !e.from) return null;
  if (e.source === "app") {
    const a = state.snap.apps.find((x) => x.id === e.id);
    return a && a.backTo === e.from && a.installedVersion === e.to ? { app: e.id } : null;
  }
  return mgrMeta(e.source)?.versions ? { manager: e.source, dir: e.dir, id: e.id, name: e.name, kind: e.kind, from: e.from, to: e.to } : null;
}

async function undoChange(u) {
  if (u.app) {
    await goBack(state.snap.apps.find((a) => a.id === u.app));
    return loadHistory();
  }
  const m = mgrMeta(u.manager);
  if (!(await confirmBox(`Go back to ${u.name} ${u.from}?`, `${esc(m.name)} installs ${esc(u.from)} again${u.to ? `, and ${esc(u.to)} won't be offered: the next version will` : ""}.`, "Go back"))) return;
  const pkg = { id: u.id, name: u.name, kind: u.kind || null, version: u.to || null, latest: u.from, description: null };
  const ok = await runTask({ manager: u.manager, dir: u.dir || null, action: "installversion", pkg, title: `Going back to ${u.name} ${u.from} (${m.name})` });
  if (ok && u.to) await holdPkg(u.manager, u.dir || null, { ...pkg, version: u.from }, u.to, true);
  loadHistory();
}

async function clearHistory() {
  if (!(await confirmBox("Clear the history?", "The list of what was installed, updated and removed is deleted. Your apps and packages aren't touched.", "Clear"))) return;
  await invoke("history_clear").catch((e) => toast(String(e), true));
  loadHistory();
}

// ── Launcher ────────────────────────────────────────────────────────────────────────
function renderLauncher() {
  const s = state.snap.settings;
  if (!state.catalog) loadCatalog();
  const menuName = state.snap.platform.os === "macos" ? "menu bar" : "system tray";
  header("Launcher", isMobile() ? "Your apps, one tap away" : `Your apps, one click away here and in the ${menuName}`, [
    { label: "Discover apps", kind: "ghost", onClick: () => go({ kind: "discover" }) },
    ...(isMobile() ? [] : [{ label: "Add any app…", onClick: addAnyApp }]),
  ]);
  const items = s.launcher;
  let html = isMobile()
    ? ""
    : `<div class="notice launch-note"><label class="check"><input type="checkbox" id="l-tray" ${s.trayApps ? "checked" : ""}> Show apps in the ${menuName} popover</label><span class="meta">Then choose which with each app's switch.</span></div>`;
  if (!items.length) {
    html += `<div class="empty"><h3>Nothing here yet</h3><p>Add apps you've installed from Discover (★), or any app on this ${isMobile() ? "device" : "computer"}.</p><button class="btn primary" id="l-go">Discover apps</button></div>`;
  } else {
    html += `<div class="launch-grid">${items
      .map(
        (it, i) => `<div class="lcard" data-i="${i}">
        <button class="lopen" data-open title="${esc(it.command ? `Run: ${it.command}` : `Open ${it.name}`)}">${it.command ? `<span class="tile mono cmd" style="width:56px;height:56px">&gt;_</span>` : appTile({ name: it.name }, it.path, 56)}<span>${esc(it.name)}</span></button>
        <div class="lctl">${isMobile() ? "" : `<label class="switch" title="Show in the ${menuName}"><input type="checkbox" data-menu ${it.menu ? "checked" : ""} ${s.trayApps ? "" : "disabled"}><i></i><span>${menuName === "menu bar" ? "Menu bar" : "Tray"}</span></label>`}
          <button class="btn small ghost" data-move="-1" ${i ? "" : "disabled"} title="Move earlier">←</button><button class="btn small ghost" data-move="1" ${i < items.length - 1 ? "" : "disabled"} title="Move later">→</button>
          <button class="btn small ghost danger" data-remove title="Remove from the launcher">✕</button></div>
      </div>`
      )
      .join("")}</div>`;
  }
  // Installed apps from Discover and releases that could join.
  const suggestions = [];
  for (const a of allApps()) {
    const h = state.have[a.key];
    if (a.launcher && (h?.path || h?.package) && !items.some((x) => x.key === a.key) && !suggestions.some((x) => x.id === a.id)) suggestions.push(a);
  }
  if (suggestions.length) {
    html += `<h3 class="sub-head">Installed, not in your launcher</h3><div class="suggest">${suggestions
      .slice(0, 24)
      .map((a) => `<button class="sugg" data-add="${esc(a.key)}">${appTile(a, null, 28)}<span>${esc(a.name)}</span><b>+</b></button>`)
      .join("")}</div>`;
  }
  const el = $("#content");
  el.innerHTML = html;
  $("#l-go", el)?.addEventListener("click", () => go({ kind: "discover" }));
  const lt = $("#l-tray", el);
  if (lt) lt.onchange = async () => { s.trayApps = lt.checked; await saveSettings(); rerender(); };
  for (const c of el.querySelectorAll(".lcard")) {
    const key = items[Number(c.dataset.i)].key;
    const cur = () => state.snap.settings.launcher;
    const at = () => cur().findIndex((x) => x.key === key);
    const it = items[Number(c.dataset.i)];
    c.querySelector("[data-open]").onclick = async () => {
      try {
        await invoke("launcher_open", { key: it.key });
      } catch (e) {
        toast(String(e), true);
      }
    };
    const m = c.querySelector("[data-menu]");
    if (m) m.onchange = () => setMenu(it.key, m.checked);
    for (const b of c.querySelectorAll("[data-move]")) b.onclick = async () => {
      const L = cur(), i = at(), j = i + Number(b.dataset.move);
      if (i < 0 || j < 0 || j >= L.length) return;
      [L[i], L[j]] = [L[j], L[i]];
      await saveSettings();
      rerender();
    };
    c.querySelector("[data-remove]").onclick = async () => { const i = at(); if (i >= 0) cur().splice(i, 1); await saveSettings(); renderNav(); rerender(); };
  }
  for (const b of el.querySelectorAll("[data-add]")) b.onclick = () => { const a = allApps().find((x) => x.key === b.dataset.add); if (a) togglePin(a, true); };
  if (!Object.keys(state.have).length) refreshHave();
}

async function addAnyApp() {
  const os = state.snap.platform.os;
  const pickApps = async () => {
    let paths;
    try {
      paths = await dialog.open({
        multiple: true,
        directory: false,
        title: "Choose apps",
        defaultPath: os === "macos" ? "/Applications" : undefined,
        filters: os === "windows" ? [{ name: "Apps", extensions: ["exe", "lnk", "bat", "cmd"] }] : os === "linux" ? [{ name: "Apps", extensions: ["desktop", "AppImage", "*"] }] : [{ name: "Apps", extensions: ["app"] }],
      });
    } catch (e) {
      return toast(String(e), true);
    }
    const list = Array.isArray(paths) ? paths : paths ? [paths] : [];
    for (const path of list) {
      if (state.snap.settings.launcher.some((x) => x.path === path)) continue;
      const name = path.split(/[\\/]/).pop().replace(/\.(app|exe|lnk|desktop|AppImage|bat|cmd)$/i, "");
      state.snap.settings.launcher.push({ key: `path:${path}`, name, path, names: [], package: null, menu: false, command: null, dir: null, terminal: false });
    }
    if (list.length) {
      await saveSettings();
      toast(list.length === 1 ? "Added to your launcher" : `Added ${list.length} apps to your launcher`);
      renderNav();
      rerender();
    }
  };
  const shown = modal({
    title: "Add to your launcher",
    sub: "Apps on this computer, or a command you run often.",
    body: `<div class="add-pick">
        <button class="add-card" id="add-apps" type="button"><span class="add-ic">${appTile({ name: "App" }, null, 34).replace(/>A</, ">+<")}</span><span><b>Apps</b><small>Choose one or more from ${os === "macos" ? "Applications" : os === "windows" ? "the Start menu or Program Files" : "your apps"}.</small></span></button>
      </div>
      <h4 class="add-or">or a command</h4>
      <div class="form-grid">
        <label>Name<input class="field" id="cmd-name" placeholder="Deploy site" autocomplete="off"></label>
        <label>Command<input class="field mono-in" id="cmd-line" placeholder="npm run build && npx wrangler deploy" spellcheck="false" autocomplete="off"></label>
        <label>Folder (optional)<span class="token-row"><input class="field" id="cmd-dir" placeholder="~/code/site" spellcheck="false" autocomplete="off"><button class="btn small" type="button" id="cmd-browse">Choose…</button></span></label>
        <label class="check"><input type="checkbox" id="cmd-term" checked> Open in a terminal window, so its output stays</label>
      </div>`,
    actions: [
      { label: "Cancel", value: "cancel", kind: "ghost" },
      { label: "Add command", kind: "primary", value: (d) => ({ name: $("#cmd-name", d).value.trim(), line: $("#cmd-line", d).value.trim(), dir: $("#cmd-dir", d).value.trim(), terminal: $("#cmd-term", d).checked }) },
    ],
  });
  const dlg = $("#modal");
  $("#add-apps", dlg).onclick = () => { dlg.close(); pickApps(); };
  $("#cmd-browse", dlg).onclick = async () => {
    const d = await dialog.open({ directory: true, multiple: false, title: "The folder it runs in" }).catch(() => null);
    if (d) $("#cmd-dir", dlg).value = d;
  };
  const v = await shown;
  if (!v || v === "cancel") return;
  if (!v.line) return toast("Type the command to run", true);
  const name = v.name || v.line.split(/\s+/).slice(0, 2).join(" ");
  state.snap.settings.launcher.push({ key: `cmd:${Date.now().toString(36)}`, name, path: null, names: [], package: null, menu: false, command: v.line, dir: v.dir || null, terminal: v.terminal });
  await saveSettings();
  toast(`${name} is in your launcher`);
  renderNav();
  rerender();
}

// ── Welcome ─────────────────────────────────────────────────────────────────────────
// Shown on first launch, and once to existing users when it gains something new, so new
// features (like the menu bar apps) are their choice rather than a surprise.
// 2: iokig's other apps. Whoever has done the setup before gets only that screen.
// 3: what macOS lets Pakyard do with other apps.
const WELCOME = 3;

function welcomeDue() {
  return (state.snap.settings.welcome || 0) < WELCOME;
}

async function showWelcome(again = false) {
  const s = state.snap.settings;
  const os = state.snap.platform.os;
  const mobile = isMobile();
  const store = state.snap.edition === "store";
  const onlyNew = !again && s.welcome >= 1;
  let finder = await invoke("mac_permission", { ask: false }).catch(() => null);
  const existing = !again && (state.snap.apps.length > 0 || state.snap.workspaces.length > 0 || s.updateLastCheck > 0);
  const menuName = os === "macos" ? "menu bar" : "system tray";
  const draft = { ...s };
  const origTheme = s.theme;
  let canInstall = true;
  if (os === "android") canInstall = await invoke("install_permission", { ask: false }).catch(() => true);
  let wantPls = false;
  // Already set up (or another tool owns the name): no need to ask.
  const cli = mobile || store ? null : await invoke("cli_status", { name: null }).catch(() => null);
  const askPls = !!cli && !cli.path && !cli.conflict && cli.available !== false;
  const steps = [
    {
      id: "hello",
      html: () => `<div class="wl-hero"><img src="mark.svg" alt="" width="56" height="56"><h1>${existing ? "Pakyard has something new" : "Welcome to Pakyard"}</h1>
        <p>${existing
          ? `<b>Discover</b> lists iokig's apps and curated collections (developer tools, video, photo and more) and installs each the best way for this ${mobile ? "device" : "computer"}. A <b>Launcher</b> keeps the apps you use${mobile ? "" : `, and the ${menuName} icon can open them too`}. Take a moment to choose how you want it; your current settings are already filled in.`
          : `Pakyard keeps every app and package on this ${mobile ? "device" : "computer"} up to date: apps from GitHub, GitLab and Codeberg releases${mobile ? "" : ", Homebrew, winget, apt, npm, pip and the rest, and system updates"}. A few choices first; you can change any of them in Settings.`}</p></div>`,
    },
    {
      id: "look",
      html: () => `<h2>How should it look?</h2><div class="wl-themes">${["system", "light", "dark"]
        .map((t) => `<button class="wl-theme${draft.theme === t ? " on" : ""}" data-theme-pick="${t}"><span class="sw ${t}"></span>${t === "system" ? "Match the system" : t[0].toUpperCase() + t.slice(1)}</button>`)
        .join("")}</div>`,
    },
    {
      id: "apps",
      html: () => `<h2>Apps and the launcher</h2>
        <label class="wl-opt"><input type="checkbox" id="w-cat" ${draft.catalogsOfficial ? "checked" : ""}><span><b>Show Discover</b><small>iokig's apps and the curated lists from Pakyard's repository. They refresh once a day; nothing about you is sent.</small></span></label>
        ${mobile ? "" : `<label class="wl-opt"><input type="checkbox" id="w-trayapps" ${draft.trayApps ? "checked" : ""}><span><b>Apps in the ${menuName}</b><small>The ${menuName} icon opens a panel with your updates${draft.trayApps ? "" : ""} and, with this on, the launcher apps you choose. Off by default: you pick each app.</small></span></label>`}`,
    },
    ...(mobile
      ? []
      : [
          {
            id: "desk",
            html: () => `<h2>Running in the background</h2>
              <label class="wl-opt"><input type="checkbox" id="w-tray" ${draft.tray ? "checked" : ""}><span><b>${os === "macos" ? "Menu bar" : "Tray"} icon</b><small>Shows what's waiting. Closing the window${os === "macos" ? " or pressing ⌘Q" : ""} keeps Pakyard there; quit from the icon.</small></span></label>
              ${store ? "" : `<label class="wl-opt"><input type="checkbox" id="w-login" ${draft.launchAtLogin ? "checked" : ""}><span><b>Start at login</b><small>Quietly, in the ${menuName}, so checks keep running.</small></span></label>`}`,
          },
        ]),
    {
      id: "updates",
      html: () => `<h2>Updates</h2>
        <label class="wl-opt"><span><b>Check for new releases</b><small>Tracked apps are checked in the background.</small></span><select class="field" id="w-every">${[[0, "Never"], [1, "Every hour"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Daily"]]
          .map(([v, l]) => `<option value="${v}" ${draft.checkEveryHours === v ? "selected" : ""}>${l}</option>`)
          .join("")}</select></label>
        <label class="wl-opt"><input type="checkbox" id="w-onopen" ${draft.checkOnOpen ? "checked" : ""}><span><b>Check when Pakyard opens too</b><small>So the list is fresh whenever you look.</small></span></label>
        ${mobile || store ? "" : `<label class="wl-opt"><input type="checkbox" id="w-mgr" ${draft.checkManagers ? "checked" : ""}><span><b>Package managers and system updates too</b><small>Homebrew, winget, apt, npm and the rest, in the same checks.</small></span></label>`}
        <label class="wl-opt"><input type="checkbox" id="w-notify" ${draft.notify ? "checked" : ""}><span><b>Notify me</b><small>A notification when something new is ready.</small></span></label>
        ${store ? "" : `<label class="wl-opt"><input type="checkbox" id="w-self" ${draft.updateCheck ? "checked" : ""}><span><b>Tell me about new versions of Pakyard</b><small>Checks GitHub once a day.</small></span></label>`}
        ${mobile ? `<label class="wl-opt"><input type="checkbox" id="w-bg" ${draft.backgroundAndroid ? "checked" : ""}><span><b>Keep checking while Pakyard is closed</b><small>Android runs the check every few hours.</small></span></label>` : ""}`,
    },
    ...(os === "android"
      ? [
          {
            id: "android",
            html: () => `<h2>Installing apps</h2><p class="wl-p">Android asks before an app can install others. Allow Pakyard once and its Install buttons work from then on.</p>
              <div class="wl-perm ${canInstall ? "ok" : ""}">${canInstall ? "✓ Pakyard can install apps" : `<button class="btn primary" id="w-allow">Allow installing apps</button>`}</div>`,
          },
        ]
      : []),
    ...(!finder || (onlyNew && finder === "granted")
      ? []
      : [
          {
            id: "perms",
            html: () => `<h2>What macOS lets Pakyard do</h2><p class="wl-p">macOS checks with you before one app changes another. Settle it here and removing or updating apps works from the start. It's in Settings → Permissions too.</p>
              ${macPermRows(finder).map(([name, about, act]) => `<div class="wl-opt plain"><span><b>${name}</b><small>${about}</small></span>${act}</div>`).join("")}`,
          },
        ]),
    ...(!askPls
      ? []
      : [
          {
            id: "pls",
            html: () => `<h2>One more: the <code>pls</code> command</h2><p class="wl-p">Ask your computer nicely from any terminal: <code>pls install ripgrep</code>, <code>pls update</code>, <code>pls run notes</code>.</p>
              <label class="wl-opt"><input type="checkbox" id="w-pls" ${wantPls ? "checked" : ""}><span><b>Add the pls command</b><small>Pakyard puts a small launcher on your PATH. Remove it any time in Settings → Command line.</small></span></label>`,
          },
        ]),
  ];
  // Last, once Pakyard can install things: iokig's other apps for this system.
  const wanted = new Set();
  let offers = null; // null while the list loads
  if (!store) {
    steps.push({
      id: "more",
      when: () => draft.catalogsOfficial && offers?.length !== 0,
      html: () => `<h2>Want any of these?</h2><p class="wl-p">Free apps from the maker of Pakyard. ${offers?.some((a) => primaryFor(a).act === "install") ? "Tick the ones you'd like: Pakyard installs them and keeps them up to date. " : ""}They're in Discover whenever you want them.</p>
        ${!offers ? `<div class="loading">${spinner} Looking up what runs here…</div>` : `<div class="wl-apps">${offers.map(offerRow).join("")}</div>`}`,
    });
  }
  const offerRow = (a) => {
    const p = primaryFor(a);
    const text = `${appTile(a, null, 40)}<span><b>${esc(a.name)}</b><small>${esc(a.description)}</small></span>`;
    if (p.act === "install") return `<label class="wl-opt"><input type="checkbox" data-want="${esc(a.key)}" ${wanted.has(a.key) ? "checked" : ""}>${text}</label>`;
    if (p.act === "link") return `<div class="wl-opt plain">${text}<button class="btn small" data-offer-link="${esc(p.route.url)}">${esc(p.label)}</button></div>`;
    return `<div class="wl-opt plain">${text}<span class="tag good">installed</span></div>`;
  };
  const shown = () => steps.filter((x) => !x.when || x.when());
  const findOffers = async () => {
    while (state.catalog?.status === "loading") await new Promise((r) => setTimeout(r, 100));
    if (!allApps().some((a) => a.catalog.official)) await loadCatalog();
    await refreshHave();
    offers = allApps().filter((a) => a.catalog.official && a.list.id === "iokig" && a.id !== "pakyard" && a.supported && (state.have[a.key]?.via || state.have[a.key]?.path || a.routes.some((r) => r.available && (r.action === "install" || (mobile && r.kind === "play")))));
    // Nothing left to offer: no step.
    if (offers.every((a) => state.have[a.key]?.via || state.have[a.key]?.path)) offers = [];
  };
  if (onlyNew) {
    const fresh = steps.filter((x) => x.id === "perms" || (x.id === "more" && s.welcome < 2));
    if (fresh.some((x) => x.id === "more")) {
      if (draft.catalogsOfficial) await findOffers();
      if (!offers?.length) fresh.pop();
    }
    if (!fresh.length) {
      state.snap.settings.welcome = WELCOME;
      return saveSettings();
    }
    steps.splice(0, steps.length, ...fresh);
  }
  let i = 0;
  const box = document.createElement("div");
  box.className = "welcome";
  document.body.appendChild(box);
  const collect = () => {
    const v = (id) => box.querySelector("#" + id);
    if (v("w-cat")) draft.catalogsOfficial = v("w-cat").checked;
    if (v("w-trayapps")) draft.trayApps = v("w-trayapps").checked;
    if (v("w-tray")) draft.tray = v("w-tray").checked;
    if (v("w-login")) draft.launchAtLogin = v("w-login").checked;
    if (v("w-onopen")) draft.checkOnOpen = v("w-onopen").checked;
    if (v("w-every")) draft.checkEveryHours = Number(v("w-every").value);
    if (v("w-mgr")) draft.checkManagers = v("w-mgr").checked;
    if (v("w-notify")) draft.notify = v("w-notify").checked;
    if (v("w-self")) draft.updateCheck = v("w-self").checked;
    if (v("w-bg")) draft.backgroundAndroid = v("w-bg").checked;
    if (v("w-pls")) wantPls = v("w-pls").checked;
  };
  return new Promise((resolve) => {
    const finish = async () => {
      collect();
      const hadLists = state.snap.settings.catalogsOfficial;
      const get = draft.catalogsOfficial ? (offers || []).filter((a) => wanted.has(a.key)) : [];
      Object.assign(state.snap.settings, onlyNew ? {} : draft, { welcome: WELCOME });
      await saveSettings();
      if (!onlyNew && draft.notify && T.notification) T.notification.isPermissionGranted().then((ok) => ok || T.notification.requestPermission()).catch(() => {});
      if (wantPls) invoke("cli_install", { name: "pls" }).then(() => toast("pls is ready: open a new terminal and try pls help")).catch((e) => toast(String(e), true));
      if (!state.catalog || draft.catalogsOfficial !== hadLists) loadCatalog(true);
      box.classList.add("out");
      setTimeout(() => box.remove(), 220);
      renderNav();
      if (get.length) {
        // Where their progress shows.
        state.discover = { list: `${get[0].catalog.key}/${get[0].list.id}`, q: "" };
        go({ kind: "discover" });
      } else render();
      resolve();
      // One after another: Android's installer shows one question at a time.
      for (const a of get) {
        const p = primaryFor(a);
        if (p.act === "install") await installRoute(a, p.route);
      }
    };
    const nextLabel = () => (i < shown().length - 1 ? (i === 0 && !onlyNew ? "Let's go" : "Next") : wanted.size && draft.catalogsOfficial ? `Install ${wanted.size}` : "Done");
    const draw = () => {
      const steps = shown();
      i = Math.min(i, steps.length - 1);
      const st = steps[i];
      box.innerHTML = `<div class="wl-card">
        <div class="wl-body">${st.html()}</div>
        <div class="wl-foot"><div class="wl-dots">${steps.length < 2 ? "" : steps.map((_, j) => `<i class="${j === i ? "on" : j < i ? "done" : ""}"></i>`).join("")}</div>
          ${i > 0 ? `<button class="btn ghost" id="w-back">Back</button>` : `<button class="btn ghost" id="w-skip">${existing && !onlyNew ? "Keep my settings" : "Skip"}</button>`}
          <button class="btn primary" id="w-next">${nextLabel()}</button></div></div>`;
      for (const b of box.querySelectorAll("[data-theme-pick]")) b.onclick = () => {
        draft.theme = b.dataset.themePick;
        state.snap.settings.theme = draft.theme;
        applyTheme();
        draw();
      };
      for (const c of box.querySelectorAll("[data-want]")) c.onchange = () => {
        c.checked ? wanted.add(c.dataset.want) : wanted.delete(c.dataset.want);
        box.querySelector("#w-next").textContent = nextLabel();
      };
      for (const b of box.querySelectorAll("[data-offer-link]")) b.onclick = () => invoke("open_url", { url: b.dataset.offerLink }).catch((e) => toast(String(e), true));
      if (st.id === "perms") wireMacPerms(box, async () => {
        finder = (await invoke("mac_permission", { ask: false }).catch(() => null)) || finder;
        if (box.isConnected && shown()[i]?.id === "perms") draw();
      });
      box.querySelector("#w-allow")?.addEventListener("click", async () => {
        canInstall = await invoke("install_permission", { ask: true }).catch(() => false);
        // Android returns before the user decides: check again when Pakyard is back in front.
        const again = async () => {
          if (document.visibilityState !== "visible") return;
          canInstall = await invoke("install_permission", { ask: false }).catch(() => canInstall);
          document.removeEventListener("visibilitychange", again);
          if (steps[i].id === "android") draw();
        };
        document.addEventListener("visibilitychange", again);
      });
      box.querySelector("#w-back")?.addEventListener("click", () => { collect(); i--; draw(); });
      box.querySelector("#w-skip")?.addEventListener("click", async () => {
        state.snap.settings.welcome = WELCOME;
        if (!onlyNew) state.snap.settings.theme = origTheme;
        applyTheme();
        await saveSettings();
        box.remove();
        resolve();
      });
      box.querySelector("#w-next").onclick = () => {
        collect();
        if (i >= shown().length - 1) finish();
        else {
          i++;
          draw();
        }
      };
    };
    draw();
    // Only the dots and this step depend on it: a step being filled in is left alone.
    if (!store && !onlyNew) findOffers().catch(() => (offers = [])).then(() => {
      if (!box.isConnected) return;
      const now = shown();
      if (!now[i] || now[i].id === "more" || box.querySelectorAll(".wl-dots i").length !== now.length) {
        collect();
        draw();
      }
    });
  });
}

start().catch((e) => {
  document.body.innerHTML = `<pre style="padding:20px;color:#ef7461">${esc(e?.stack || e)}</pre>`;
});
