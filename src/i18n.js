// The window's language. The code writes English; anything shown is looked up in
// i18n/<code>.js on its way to the screen, and stays English when it isn't there. Keys are the
// English text, with {} for a part that changes: "{} updates waiting".
//
// Names, versions, descriptions, logs and release notes are never translated.

export const LANGUAGES = { en: "English", de: "Deutsch", es: "Español", fr: "Français", "pt-BR": "Português (Brasil)", ja: "日本語", "zh-Hans": "简体中文" };

let exact = null; // Map, or null for English
let patterns = [];
let code = "en";
const seen = new Map(); // English → what's shown
const source = new WeakMap(); // text node or element → { en, out } per attribute

/// "system" → the computer's language, when there's a translation for it.
export function resolve(want, preferred = navigator.languages || [navigator.language]) {
  if (LANGUAGES[want]) return want;
  for (const p of preferred) {
    const l = String(p || "").toLowerCase();
    if (l.startsWith("en")) return "en";
    if (l.startsWith("pt")) return "pt-BR";
    // Only simplified Chinese is here; readers of traditional would rather choose.
    if (l.startsWith("zh")) { if (!/hant|tw|hk|mo/.test(l)) return "zh-Hans"; else continue; }
    const hit = Object.keys(LANGUAGES).find((k) => l === k || l.startsWith(`${k}-`));
    if (hit) return hit;
  }
  return "en";
}

export const locale = () => (code === "en" ? [] : code);

export function build(table) {
  const map = new Map(Object.entries(table));
  const pats = [...map]
    .filter(([k]) => k.includes("{}"))
    .sort(([a], [b]) => b.replaceAll("{}", "").length - a.replaceAll("{}", "").length)
    .map(([k, v]) => [new RegExp(`^${k.split("{}").map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("(.+?)")}$`, "s"), v]);
  return [map, pats];
}

export function lookUp(map, pats, en) {
  const hit = map.get(en);
  if (hit !== undefined) return hit;
  for (const [re, out] of pats) {
    const m = re.exec(en);
    if (!m) continue;
    let i = 0;
    return out.replace(/\{(\d?)\}/g, (_, n) => { const part = m[n ? Number(n) : ++i] ?? ""; return map.get(part) ?? part; });
  }
  return en;
}

export function tr(en) {
  if (!exact || !en) return en;
  const t = en.trim();
  if (!t || !/[A-Za-z]/.test(t)) return en;
  let out = seen.get(t);
  if (out === undefined) {
    out = lookUp(exact, patterns, t);
    if (seen.size > 5000) seen.clear();
    seen.set(t, out);
  }
  return out === t ? en : en.replace(t, () => out);
}

const SKIP = "[translate=no], .selectable, .md, code, pre, textarea, script, style, .ver, .ddesc, .pd-desc, .pkg-open .meta, .avatar, .tile, .glyph";
const NAMES = ".name, .dname > b, .mgr-name";
const ATTRS = ["title", "placeholder", "aria-label"];

function swap(node, slot, now, put) {
  let s = source.get(node);
  if (!s) source.set(node, (s = {}));
  const en = s[slot] && s[slot].out === now ? s[slot].en : now;
  const out = tr(en);
  s[slot] = { en, out };
  if (out !== now) put(out);
}

/// A bold word or link inside a sentence that stays English stays English with it.
function midSentence(el) {
  if (!/^(B|A|I|EM|STRONG)$/.test(el.tagName)) return false;
  return [...el.parentElement.childNodes].some((n) => {
    if (n.nodeType !== 3 || !/[A-Za-z]{2}/.test(n.data)) return false;
    const was = source.get(n)?.text;
    return !(was && was.out === n.data && was.out !== was.en) && tr(n.data) === n.data;
  });
}

export function translate(root) {
  if (!exact && !translate.used) return;
  translate.used = true;
  if (root.nodeType === 3) {
    const p = root.parentElement;
    if (p && !p.closest(SKIP) && !p.matches(NAMES) && !midSentence(p)) swap(root, "text", root.data, (v) => (root.data = v));
    return;
  }
  if (root.nodeType !== 1) return;
  for (const el of [root, ...root.querySelectorAll("[title], [placeholder], [aria-label]")]) {
    for (const a of ATTRS) if (el.hasAttribute(a)) swap(el, a, el.getAttribute(a), (v) => el.setAttribute(a, v));
  }
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) translate(walk.currentNode);
}

export async function setLanguage(want) {
  const next = resolve(want);
  if (next === code) return;
  let table = null;
  if (next !== "en") table = (await import(`./i18n/${next}.js`)).default;
  code = next;
  document.documentElement.lang = code;
  seen.clear();
  [exact, patterns] = table ? build(table) : [null, []];
  translate(document.body);
}
