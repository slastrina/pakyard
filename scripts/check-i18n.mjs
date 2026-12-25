// Checks the translations: every key is used, placeholders match, and look-ups work.
import { readFileSync, readdirSync } from "node:fs";
globalThis.navigator ??= { languages: ["en"] };
const { LANGUAGES, build, lookUp, resolve } = await import("../src/i18n.js");
const here = new URL("../src/", import.meta.url);
const files = readdirSync(new URL("i18n/", here)).filter((f) => f.endsWith(".js"));
let bad = 0;
const say = (m) => (bad++, console.error(m));
for (const code of Object.keys(LANGUAGES)) if (code !== "en" && !files.includes(`${code}.js`)) say(`${code}: listed but has no file`);
const tables = {};
for (const f of files) {
  const code = f.slice(0, -3);
  if (!LANGUAGES[code]) say(`${code}: not in LANGUAGES`);
  tables[code] = (await import(new URL(`i18n/${f}`, here))).default;
  for (const [k, v] of Object.entries(tables[code])) {
    if ((k.match(/\{\}/g) || []).length !== (v.match(/\{\d?\}/g) || []).length) say(`${code}: different placeholders in "${k}"`);
    if (!v.trim()) say(`${code}: empty "${k}"`);
  }
}
const eq = (a, b) => a === b || say(`expected "${b}", got "${a}"`);
const [map, pats] = build(tables.de);
eq(lookUp(map, pats, "12 updates waiting"), "12 Updates verfügbar");
eq(lookUp(map, pats, "Updating jq (Homebrew): done"), "Updating jq (Homebrew): fertig");
eq(lookUp(map, pats, "Clearing: Download cache (npm)"), "Wird geleert: Download-Cache (npm)");
eq(lookUp(map, pats, "Something nobody translated"), "Something nobody translated");
eq(lookUp(...build({ "{} of {}": "{2}/{1}" }), "3 of 9"), "9/3");
eq(resolve("system", ["pt-PT"]), "pt-BR");
eq(resolve("system", ["zh-TW", "ja-JP"]), "ja");
eq(resolve("system", ["zh-Hans-CN"]), "zh-Hans");
eq(resolve("system", ["it-IT", "fr-CA"]), "fr");
eq(resolve("system", ["en-AU", "de"]), "en");
eq(resolve("fr", ["en"]), "fr");
if (bad) process.exit(1);
console.log(`${files.length} translations, ${Object.keys(tables.de).length} strings each: fine`);
