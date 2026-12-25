// What a screen reader and a keyboard need, added to whatever the pages draw: names for
// controls that only make sense next to something, and focus on things that take a click.

let ids = 0;
const CLICKABLE = "[data-details]:not(button), .toast.link, [data-sel-row]";

export function polish(root) {
  if (root.nodeType !== 1) return;
  const all = (sel) => [...(root.matches(sel) ? [root] : []), ...root.querySelectorAll(sel)];
  for (const el of all(".spin")) el.setAttribute("aria-hidden", "true");
  for (const el of all(".glyph, .avatar, .tile")) el.setAttribute("aria-hidden", "true");
  // A row's name opens its details. Its version does too: once is enough for the keyboard.
  for (const el of all(CLICKABLE)) {
    if (el.tagName === "SPAN") continue;
    el.setAttribute("role", "button");
    el.tabIndex = 0;
  }
  // "Update" → "Update jq".
  for (const row of all(".row, .dcard")) {
    const name = row.querySelector(".name, .dname > b")?.firstChild?.textContent?.trim();
    if (!name) continue;
    for (const b of row.querySelectorAll("button")) {
      if (b.dataset.named) continue;
      const text = b.getAttribute("aria-label") || (/\p{L}/u.test(b.textContent) ? b.textContent.trim() : b.title);
      b.dataset.named = "1";
      if (text && !text.includes(name)) b.setAttribute("aria-label", `${text} ${name}`);
    }
    for (const i of row.querySelectorAll("label.sel input")) i.setAttribute("aria-label", name);
  }
  // Buttons that are only a mark take their name from the tooltip.
  for (const b of all("button[title]")) if (!b.hasAttribute("aria-label") && !/\p{L}/u.test(b.textContent)) b.setAttribute("aria-label", b.title);
  // In Settings, the words on the left name the control on the right.
  for (const set of all(".set")) {
    const words = set.firstElementChild;
    if (!words) continue;
    const says = words.querySelector("p");
    const head = [...words.childNodes].filter((n) => n !== says).map((n) => n.textContent).join(" ").trim();
    for (const c of set.querySelectorAll("select, input:not([type=checkbox])")) if (!c.labels?.length && !c.hasAttribute("aria-label")) c.setAttribute("aria-label", head);
    if (says) {
      says.id ||= `says-${++ids}`;
      for (const c of set.querySelectorAll("select, input")) c.setAttribute("aria-describedby", says.id);
    }
  }
  for (const i of all("input[placeholder]")) if (!i.labels?.length && !i.hasAttribute("aria-label")) i.setAttribute("aria-label", i.placeholder);
}

document.addEventListener("keydown", (e) => {
  if ((e.key !== "Enter" && e.key !== " ") || e.target.tagName === "BUTTON") return;
  if (e.target.getAttribute?.("role") !== "button") return;
  e.preventDefault();
  e.target.click();
});

const FOCUSABLE = "button, a[href], [tabindex='0'], summary, input, select";

/// Pages are redrawn whole. Remembers what had the focus inside `root` and gives it back to
/// the same control afterwards, so the keyboard doesn't start over at the top.
export function keepFocus(root, draw) {
  const el = document.activeElement;
  const inside = el && el !== root && root.contains(el);
  const sign = (x) => x.id || `${x.tagName}|${x.dataset.nav || x.dataset.tab || ""}|${x.getAttribute("aria-label") || x.textContent.trim()}`;
  const was = inside && sign(el);
  const nth = inside && [...root.querySelectorAll(FOCUSABLE)].filter((x) => sign(x) === was).indexOf(el);
  draw();
  if (!inside || root.contains(document.activeElement)) return;
  // The new page has been named by the time this runs.
  queueMicrotask(() => {
    if (document.activeElement !== document.body) return;
    [...root.querySelectorAll(FOCUSABLE)].filter((x) => sign(x) === was)[nth]?.focus({ preventScroll: true });
  });
}
