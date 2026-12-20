// The menu bar / tray popover: what's waiting, Review updates, and the apps you keep here.
const T = window.__TAURI__;
const invoke = T.core.invoke;
const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const isMac = navigator.userAgent.includes("Mac");
document.documentElement.classList.toggle("mac", isMac);

let st = null;
let query = "";
let pick = 0;
const icons = new Map();

const NAMES = { apps: "Apps", brew: "Homebrew", mas: "App Store", winget: "winget", choco: "Chocolatey", scoop: "Scoop", apt: "APT", dnf: "dnf", pacman: "pacman", flatpak: "Flatpak", snap: "Snap", npm: "npm", pnpm: "pnpm", yarn: "Yarn", pip: "pip", pipx: "pipx", poetry: "Poetry", uv: "uv", cargo: "Cargo", gem: "RubyGems", softwareupdate: "macOS", windowsupdate: "Windows", msstore: "Microsoft Store", fwupd: "Firmware" };
const HUES = [24, 200, 140, 280, 340, 50, 170, 310, 100, 230];

function theme(t) {
  const light = t === "light" || (t !== "dark" && matchMedia("(prefers-color-scheme: light)").matches);
  document.documentElement.dataset.theme = light ? "light" : "dark";
}

function tile(a) {
  if (a.command) return `<span class="mono cmd">&gt;_</span>`;
  const ic = icons.get(a.path);
  if (ic) return `<img src="${ic}" alt="">`;
  let h = 0;
  for (const c of a.name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const hue = HUES[h % HUES.length];
  const letters = a.name.replace(/[^A-Za-z0-9 ]/g, "").split(/\s+/).filter(Boolean).slice(0, 2).map((w) => w[0]).join("").toUpperCase() || "?";
  return `<span class="mono" style="--h:${hue}">${esc(letters)}</span>`;
}

function renderUpdates() {
  const el = $("#updates");
  const n = st.count;
  if (!n) {
    el.className = "updates calm";
    el.innerHTML = `<div class="big ok"><svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 10.5 3.2 3.2L15 7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg></div>
      <div class="what"><b>Everything's up to date</b><span>Apps and packages Pakyard watches</span></div>
      <button class="ghost-btn" id="check">Check now</button>`;
    $("#check").onclick = () => invoke("popover_do", { action: "check" });
    return;
  }
  el.className = "updates";
  const parts = (st.parts || []).filter(([, c]) => c > 0).sort((a, b) => b[1] - a[1]);
  const chips = parts.slice(0, 4).map(([k, c]) => `<span class="chip"><i></i>${esc(NAMES[k] || k)} <b>${c}</b></span>`).join("") + (parts.length > 4 ? `<span class="chip more">+${parts.length - 4}</span>` : "");
  el.innerHTML = `<div class="count"><span class="num">${n}</span><span class="label">update${n === 1 ? "" : "s"} waiting</span></div>
    ${chips ? `<div class="chips">${chips}</div>` : ""}
    <button class="primary" id="review">Review updates<svg viewBox="0 0 20 20" aria-hidden="true"><path d="M8 5l5 5-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg></button>`;
  $("#review").onclick = () => invoke("popover_do", { action: "updates" });
}

function visible() {
  const q = query.trim().toLowerCase();
  return st.apps.filter((a) => !q || a.name.toLowerCase().includes(q));
}

function renderApps() {
  const sec = $("#apps-section");
  const grid = $("#grid");
  // Menu bar apps off: no apps section at all, just updates and the footer.
  sec.hidden = !st.trayApps;
  if (!st.trayApps) {
    requestAnimationFrame(fit);
    return;
  }
  if (!st.apps.length) {
    $("#search-wrap").hidden = true;
    $("#edit").hidden = !st.trayApps;
    $("#layout").hidden = true;
    grid.className = "grid empty";
    grid.innerHTML = `<p>Choose apps for here in Pakyard's <b>Launcher</b>: each one has a <b>Menu bar</b> switch.</p><button class="ghost-btn" id="go-launcher">Choose apps</button>`;
    $("#go-launcher").onclick = () => invoke("popover_do", { action: "launcher" });
    sec.classList.toggle("quiet", true);
    requestAnimationFrame(fit);
    return;
  }
  sec.classList.remove("quiet");
  $("#search-wrap").hidden = st.apps.length < 9;
  $("#edit").hidden = false;
  const list = visible();
  pick = Math.min(pick, Math.max(0, list.length - 1));
  grid.className = st.layout === "list" ? "grid rows" : "grid";
  for (const b of document.querySelectorAll("[data-layout]")) b.classList.toggle("on", b.dataset.layout === st.layout);
  $("#layout").hidden = false;
  grid.innerHTML = list.length
    ? list.map((a, i) => `<button class="app${i === pick && query ? " picked" : ""}" data-i="${a.index}" title="${esc(a.name)}">${tile(a)}<span class="name">${esc(a.name)}</span></button>`).join("")
    : `<p class="none">Nothing called “${esc(query)}”.</p>`;
  requestAnimationFrame(fit);
  for (const b of grid.querySelectorAll(".app")) b.onclick = () => openApp(st.apps.find((a) => String(a.index) === b.dataset.i), b);
  // Real icons arrive as they're read.
  for (const a of list) {
    if (a.path && !icons.has(a.path)) {
      icons.set(a.path, null);
      invoke("app_icon", { path: a.path }).then((ic) => {
        if (ic) {
          icons.set(a.path, ic);
          renderApps();
          fit();
        }
      });
    }
  }
}

async function openApp(a, el) {
  if (!a) return;
  el?.classList.add("launching");
  try {
    await invoke("launcher_open", { key: a.key });
    setTimeout(() => invoke("popover_hide"), 180);
  } catch (e) {
    el?.classList.remove("launching");
    el?.classList.add("missing");
    el?.setAttribute("title", String(e));
  }
}

async function refresh() {
  try {
    st = await invoke("popover_state");
  } catch {
    return;
  }
  theme(st.theme);
  $("#ver").textContent = st.newer ? `Pakyard ${st.newer} is out` : `v${st.version}`;
  $("#ver").classList.toggle("new", !!st.newer);
  renderUpdates();
  renderApps();
  fit();
}

// Size the window to what's in it: a short list makes a short panel.
let lastH = 0;
function fit() {
  const p = $("#panel");
  const g = $("#grid");
  const inset = isMac ? 0 : 12;
  // The panel's height plus whatever the app list is hiding by scrolling.
  const h = Math.ceil(p.offsetHeight + Math.max(0, g.scrollHeight - g.clientHeight) + inset);
  if (Math.abs(h - lastH) > 2) {
    lastH = h;
    invoke("popover_fit", { height: h });
  }
}

$("#iokig").onclick = () => {
  invoke("open_url", { url: "https://iokig.com" });
  invoke("popover_hide");
};
$("#kofi").onclick = () => {
  invoke("open_url", { url: "https://ko-fi.com/slastrina" });
  invoke("popover_hide");
};
$("#settings").onclick = () => invoke("popover_do", { action: "settings" });
$("#open").onclick = () => invoke("popover_do", { action: "open" });
$("#discover").onclick = () => invoke("popover_do", { action: "discover" });
for (const b of document.querySelectorAll("[data-layout]")) {
  b.onclick = () => {
    st.layout = b.dataset.layout;
    renderApps();
    invoke("popover_layout", { layout: st.layout });
  };
}
$("#edit").onclick = () => invoke("popover_do", { action: "launcher" });
$("#ver").onclick = () => invoke("popover_do", { action: "settings" });
$("#search").oninput = (e) => {
  query = e.target.value;
  pick = 0;
  renderApps();
};

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (query) {
      query = "";
      $("#search").value = "";
      renderApps();
    } else invoke("popover_hide");
    return;
  }
  if (!st?.apps?.length) return;
  const list = visible();
  if (e.key === "Enter" && list[pick]) {
    openApp(list[pick], $(`.app[data-i="${list[pick].index}"]`));
  } else if (e.key === "ArrowRight" || e.key === "ArrowDown") {
    pick = Math.min(list.length - 1, pick + (e.key === "ArrowDown" && st.layout !== "list" ? 4 : 1));
    query ||= " ";
    renderApps();
  } else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
    pick = Math.max(0, pick - (e.key === "ArrowUp" && st.layout !== "list" ? 4 : 1));
    query ||= " ";
    renderApps();
  } else if (e.key.length === 1 && !e.metaKey && !e.ctrlKey && document.activeElement !== $("#search")) {
    // Typing anywhere searches.
    $("#search-wrap").hidden = false;
    $("#search").focus();
  }
});

T.event.listen("popover-show", () => {
  query = "";
  pick = 0;
  $("#search").value = "";
  refresh();
});
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => st && theme(st.theme));
refresh();
