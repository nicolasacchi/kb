#!/usr/bin/env node
// THEMES - turn omp's themes, as Tern bundles them, into entries of kb's theme registry.
//
//   node ui/scripts/import-omp-themes.mjs <tern>/app/tern/themes/omp.json --via <tern commit>
//   node ui/scripts/import-omp-themes.mjs <omp.json> --via <commit> --report     # say what moved, write nothing
//   node ui/scripts/gen-themes.mjs                                               # then, always
//
// Run by hand when the source changes, never by a build. The same input writes the same bytes. The entries it wrote
// before (`pack: "omp"`) are replaced; every other entry of the registry is left as it is.
//
// WHERE A COLOUR COMES FROM
//   page, text, the 16 terminal colours   the theme's own `terminal` section
//   accent, ok / warning / error          the tokens of those names; on a dark page a neon one is brought down to
//                                         OKLCH 0.80 / 0.20 in its own hue, as Tern does for everything but the terminal
//   code                                  the `syntax*` tokens
//   secondary and quiet text              `muted` and `dim`, their colour capped so that they stay greys
//   card, raised row, sunken field        NOT the theme's: steps of CIE L* off the page (Tern's LADDER), so that every
//                                         theme has the same rhythm, a black one too
//   lines                                 the page, 9 / 15 / 23% of the way to the text
//   the rest of the hue wheel             the theme's colour nearest that hue, else a mix of its two neighbours
//
// Nothing is made readable here. An entry holds what the theme says; `derive.ts` moves what falls below kb's floors,
// in lightness only, and writes each move down. The one thing chosen here for more than taste: a theme whose ok, error
// and warning cannot be told apart takes the next candidate that can (its terminal's green, red and yellow, then the
// plain hue). `--report` lists all of it against the original.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  AGE_ADJACENT_FLOOR,
  AGE_BANDS,
  STATE_PAIRS,
  contrastRatio,
  deriveTheme,
  fromOklch,
  lstar,
  mixOklch,
  mixStraight,
  oklabDistance,
  parseHex,
  terminalColours,
  toHex,
  toOklch,
} from "../src/themes/derive.ts";

const PACK = "omp";
const REGISTRY = fileURLToPath(new URL("../../crates/kb-code-server/themes/registry.json", import.meta.url));
const SOURCE_URL = "https://github.com/can1357/oh-my-pi";

/// Families kb already has. Its own entries are closer to their vendors, so omp's copy is left out, except a look
/// that is another one: Rose Pine's main variant (kb has Moon and Dawn).
const KEPT = new Set(["catppuccin", "github", "gruvbox", "nord", "one", "solarized", "tokyo-night"]);
const RENAMED = {
  dark: ["omp-classic", "omp classic", "dark"],
  light: ["omp-classic", "omp classic", "light"],
  "light-aurora-day": ["aurora", "Aurora", "light"],
  "dark-rose-pine": ["rose-pine-main", "Rosé Pine Main", "dark"],
};

const argv = process.argv.slice(2);
const REPORT = argv.includes("--report");
const via = argv[argv.indexOf("--via") + 1];
const input = argv.find((a, i) => !a.startsWith("--") && argv[i - 1] !== "--via");
if (!input || !argv.includes("--via") || !/^[0-9a-f]{40}$/.test(via ?? "")) {
  console.error("usage: import-omp-themes.mjs <omp.json> --via <tern commit> [--report]");
  process.exit(2);
}
const bundle = JSON.parse(readFileSync(input, "utf8"));
if (!/^[0-9a-f]{40}$/.test(bundle.source)) throw new Error("the bundle does not name its source commit");

/* --- reading an omp theme ------------------------------------------------ */

const BASE16 = "000000 800000 008000 808000 000080 800080 008080 c0c0c0 808080 ff0000 00ff00 ffff00 0000ff ff00ff 00ffff ffffff".split(" ");
const CUBE = [0, 95, 135, 175, 215, 255];

function xterm256(i) {
  if (i < 16) return `#${BASE16[i]}`;
  if (i < 232) {
    const n = i - 16;
    return toHex({ r: CUBE[Math.floor(n / 36)], g: CUBE[Math.floor(n / 6) % 6], b: CUBE[n % 6] });
  }
  const v = 8 + (i - 232) * 10;
  return toHex({ r: v, g: v, b: v });
}

/// `#hex`, an entry of the 256-colour table, or a name followed through `vars` and the other tokens. Null when unset.
function resolve(theme, value, depth = 0) {
  if (depth > 8) return null;
  if (Number.isInteger(value) && value >= 0 && value < 256) return xterm256(value);
  if (typeof value !== "string" || value === "") return null;
  if (value.startsWith("#")) {
    const h = value.slice(1).toLowerCase();
    if (/^[0-9a-f]{3}$/.test(h)) return `#${[...h].map((c) => c + c).join("")}`;
    return /^[0-9a-f]{6}([0-9a-f]{2})?$/.test(h) ? `#${h.slice(0, 6)}` : null;
  }
  const name = value.replace(/^\$/, "");
  const next = Object.hasOwn(theme.vars, name) ? theme.vars[name] : Object.hasOwn(theme.colors, name) ? theme.colors[name] : undefined;
  return next === undefined ? null : resolve(theme, next, depth + 1);
}

/* --- colour -------------------------------------------------------------- */

const hueGap = (a, b) => Math.abs(((a - b + 540) % 360) - 180);
const lch = (l, c, h) => toHex(fromOklch({ l, c, h }));
const hexMix = (a, b, t) => toHex(mixOklch(parseHex(a), parseHex(b), t));

const shade = (page, text, t) => toHex(mixStraight(parseHex(page), parseHex(text), t));

/// `hex` in its own hue and chroma, `dl` further up or down CIE L*, never past black or white.
function stepped(hex, dl) {
  const target = Math.max(0, Math.min(100, lstar(parseHex(hex)) + dl));
  const { l, c, h } = toOklch(parseHex(hex));
  let [lo, hi] = dl < 0 ? [0, l] : [l, 1];
  for (let i = 0; i < 32; i++) {
    const mid = (lo + hi) / 2;
    if (lstar(parseHex(lch(mid, c, h))) < target) lo = mid;
    else hi = mid;
  }
  return lch((lo + hi) / 2, c, h);
}

/// Tern's steps off the page, in L*: sunken field, card, raised row. A light page's surfaces go down, so that a card
/// still shows on pure white.
const LADDER = { dark: [-2.5, 3.5, 6.5], light: [-4.5, -1.8, -3.6] };

const NEON = { l: 0.8, c: 0.2 };
function calm(hex, dark) {
  const { l, c, h } = toOklch(parseHex(hex));
  // Less than a hex can show is not worth a different colour.
  return dark && l > NEON.l && c > NEON.c + 0.002 ? lch(NEON.l, NEON.c, h) : hex;
}

/// Quiet text keeps a hint of the theme's hue, never a saturated colour.
const GREY_CHROMA = 0.03;
function tame(hex) {
  const { l, c, h } = toOklch(parseHex(hex));
  return c > GREY_CHROMA ? lch(l, GREY_CHROMA, h) : hex;
}

/* --- one look ------------------------------------------------------------ */

const ANSI = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
const BRIGHT = ANSI.map((n) => `bright${n[0].toUpperCase()}${n.slice(1)}`);
const SYNTAX = { keyword: "Keyword", string: "String", comment: "Comment", function: "Function", type: "Type", number: "Number", variable: "Variable", operator: "Operator", punctuation: "Punctuation" };

const OK_APART = 0.05;

/// Every pick of one from each list, those closest to the front of all of them first.
function byPreference(lists) {
  let out = [[]];
  for (const list of lists) out = out.flatMap((head) => list.map((_, i) => [...head, i]));
  return out
    .map((ix) => [ix, ix.reduce((a, b) => a + b, 0)])
    .sort((a, b) => a[1] - b[1])
    .map(([ix]) => ix.map((i, n) => lists[n][i]));
}

const contrast = (a, b) => contrastRatio(parseHex(a), parseHex(b));

function convert(name, theme) {
  const token = (t) => resolve(theme, theme.colors[t]);
  const term = (v) => resolve(theme, v);
  const page = term(theme.terminal.background);
  const text = term(theme.terminal.foreground);
  const ansi = theme.terminal.ansi.map(term);
  if (!page || !text || ansi.length !== 16 || ansi.some((c) => !c)) throw new Error(`${name}: no whole terminal section`);
  const dark = toOklch(parseHex(page)).l < 0.6;
  const appearance = dark ? "dark" : "light";
  const said = /^(dark|light)-(.+)$/.exec(name);
  const [family, familyName, named] = RENAMED[name] ?? [said?.[2] ?? name, null, said?.[1] ?? appearance];
  if (named !== appearance) throw new Error(`${name}: named ${named}, but its page is ${appearance}`);
  if (!RENAMED[name] && KEPT.has(family)) return null;
  const title = familyName ?? family.split("-").map((w) => w[0].toUpperCase() + w.slice(1)).join(" ");

  const pool = [
    ...Object.entries(theme.colors).filter(([k]) => !k.endsWith("Bg")).map(([, v]) => v),
    ...Object.values(theme.vars),
    ...theme.terminal.ansi,
  ]
    .map((v) => resolve(theme, v))
    .filter((c) => c && toOklch(parseHex(c)).c >= 0.05);
  const near = (hue, reach) =>
    pool.map((c) => [hueGap(toOklch(parseHex(c)).h, hue), c]).filter(([gap]) => gap <= reach).sort((a, b) => a[0] - b[0])[0]?.[1];
  const plain = (hue) => lch(dark ? 0.76 : 0.5, 0.13, hue);
  const list = (...cs) => [...new Set(cs.filter(Boolean).map((c) => calm(c, dark)))];

  const [sunken, surface, overlay] = LADDER[appearance].map((dl) => stepped(page, dl));
  const [magenta, cyan] = [ansi[5], ansi[6]].map((c) => calm(c, dark));
  const accent = calm(token("accent") ?? token("borderAccent") ?? text, dark);
  const syntax = {};
  for (const [role, t] of Object.entries(SYNTAX)) if (token(`syntax${t}`)) syntax[role] = token(`syntax${t}`);
  if (syntax.number) syntax.constant = syntax.number;
  if (syntax.keyword) syntax["constant-builtin"] = syntax.keyword;
  const terminal = Object.fromEntries(
    [...ANSI, ...BRIGHT]
      .map((slot, i) => [slot, ansi[i]])
      // On a light page a scheme's two whites are its grounds, and kb wants text in every colour but black: its own
      // pair, made of the ink, stays.
      .filter(([slot]) => dark || !/white$/i.test(slot)),
  );

  // A theme whose secondary text is its text would have one ink for two ranks.
  const second = tame(token("muted") ?? hexMix(text, page, 0.35));
  const subtle = contrast(text, page) > 1.05 * contrast(second, page) ? second : hexMix(text, page, 0.12);

  const entry = (red, green, yellow, blue, diffAdd, diffDel, diffMod) => ({
    id: `${family}-${appearance}`,
    family,
    family_name: title,
    name: `${title} ${dark ? "Dark" : "Light"}`,
    appearance,
    license: "MIT",
    source_url: SOURCE_URL,
    pack: PACK,
    anchors: {
      base: page,
      surface,
      sunken,
      overlay,
      highlightLow: shade(page, text, 0.09),
      highlightMed: shade(page, text, 0.15),
      highlightHigh: shade(page, text, 0.23),
      muted: tame(token("dim") ?? hexMix(text, page, 0.5)),
      subtle,
      text,
      red,
      orange: near(55, 15) ?? hexMix(red, yellow, 0.5),
      yellow,
      green,
      cyan,
      blue,
      violet: near(300, 22) ?? hexMix(blue, magenta, 0.5),
      magenta,
      pink: near(355, 20) ?? calm(ansi[13], dark),
      teal: near(180, 20) ?? hexMix(green, cyan, 0.5),
      accent,
      accentFg: page,
      diffAdd,
      diffDel,
      diffMod,
      scrim: dark ? sunken : text,
    },
    syntax,
    terminal,
  });
  const reds = list(token("error"), ansi[1], plain(27));
  const greens = list(token("success"), ansi[2], plain(145));
  const yellows = list(token("warning"), ansi[3], plain(92));
  const blues = list(ansi[4], ansi[12], plain(262));
  const adds = list(token("toolDiffAdded"), ansi[2], plain(145));
  const dels = list(token("toolDiffRemoved"), ansi[1], plain(27));
  const mods = list(ansi[4], token("warning"), plain(262));
  const apart = (e, only) => {
    const { colors } = deriveTheme(e);
    return STATE_PAIRS.every((p) => p.severity !== "fail" || only(p.a) !== true || oklabDistance(colors[p.a], colors[p.b]) >= p.floor);
  };
  // The ten steps of a line's age are tints of the blue on the page: on a black page a dark blue leaves two alike.
  const ages = (e) => {
    const { colors } = deriveTheme(e);
    return Array.from({ length: AGE_BANDS - 1 }, (_, i) => oklabDistance(colors[`age-band-${i}`], colors[`age-band-${i + 1}`])).every((d) => d >= AGE_ADJACENT_FLOOR);
  };
  // Beyond the pairs kb's own looks are held to: ok is not warning, and not what only informs.
  const okAlone = (e) => {
    const { colors } = deriveTheme(e);
    return ["warn", "blue"].every((r) => oklabDistance(colors.green, colors[r]) >= OK_APART);
  };
  const chrome = byPreference([reds, greens, yellows, blues]).find((c) => {
    const e = entry(...c, adds[0], dels[0], mods[0]);
    return apart(e, (r) => !r.startsWith("diff")) && okAlone(e) && ages(e);
  });
  if (!chrome) throw new Error(`${name}: ok, warning and error cannot be told apart`);
  const diff = byPreference([adds, dels, mods]).find((c) => apart(entry(...chrome, ...c), (r) => r.startsWith("diff")));
  if (!diff) throw new Error(`${name}: added, removed and changed cannot be told apart`);
  const out = entry(...chrome, ...diff);

  const own = { accent: token("accent"), red: token("error"), green: token("success"), yellow: token("warning"), diffAdd: token("toolDiffAdded"), diffDel: token("toolDiffRemoved"), blue: calm(ansi[4], dark) };
  const changed = Object.entries(own).filter(([k, v]) => v && v !== out.anchors[k]).map(([k, v]) => `${k} ${v} to ${out.anchors[k]}`);
  if (changed.length) out.notes = `Not the theme's own value: ${changed.join(", ")}.`;
  return out;
}

/* --- the run ------------------------------------------------------------- */

const entries = Object.keys(bundle.themes)
  .map((name) => {
    const e = convert(name, bundle.themes[name]);
    return e && { name, e };
  })
  .filter(Boolean)
  .sort((a, b) => (a.e.family < b.e.family ? -1 : a.e.family > b.e.family ? 1 : a.e.appearance < b.e.appearance ? -1 : 1));

const registry = JSON.parse(readFileSync(REGISTRY, "utf8"));
const kept = registry.themes.filter((t) => t.pack !== PACK);
const next = {
  schema: registry.schema,
  packs: {
    ...registry.packs,
    [PACK]: {
      name: "omp (oh-my-pi)",
      license: "MIT",
      copyright: ["Copyright (c) 2025 Mario Zechner", "Copyright (c) 2025-2026 Can Bölük", "Copyright (c) 2026 Stencil Labs, Inc."],
      source_url: SOURCE_URL,
      source_commit: bundle.source,
      via: "https://github.com/stencil-hq/tern",
      via_commit: via,
    },
  },
  themes: [...kept, ...entries.map(({ e }) => e)],
};

if (!REPORT) {
  writeFileSync(REGISTRY, JSON.stringify(next, null, 2) + "\n");
  console.log(`import-omp-themes: ${entries.length} looks of ${new Set(entries.map(({ e }) => e.family)).size} families; ${kept.length} left as they were`);
} else {
  const far = (a, b) => oklabDistance(parseHex(a), parseHex(b));
  /// A colour that ends this far (OKLab) from the one the theme names can be seen to have moved.
  const SEEN = 0.03;
  for (const { name, e } of entries) {
    const theme = bundle.themes[name];
    const d = deriveTheme(e);
    const t = terminalColours(e, d).slots;
    const pairs = [
      ["text", e.anchors.text, d.roles.ink],
      ["accent", resolve(theme, theme.colors.accent), d.roles.accent],
      ["ok", resolve(theme, theme.colors.success), d.roles.green],
      ["error", resolve(theme, theme.colors.error), d.roles.red],
      ["warning", resolve(theme, theme.colors.warning), d.roles.warn],
      ...Object.entries(e.syntax).map(([r, v]) => [r, v, d.roles[`syn-${r}`]]),
      ...Object.entries(t).map(([s, v]) => [`terminal ${s}`, e.terminal[s], v]),
    ];
    const moved = pairs.filter(([, a, b]) => a && far(a, b) >= SEEN).map(([what, a, b]) => `${what} ${a} to ${b} (${far(a, b).toFixed(2)})`);
    console.log(`${e.id}: ${moved.length ? moved.join("; ") : "every named colour within 0.03 of the original"}`);
  }
  // Two looks that come out nearly the same.
  const KEYS = ["bg", "ink", "accent", "red", "green", "warn", "blue", "syn-keyword", "syn-string", "syn-function", "syn-type", "syn-number"];
  const all = next.themes.map((t) => [t.id, deriveTheme(t)]);
  const close = [];
  for (let i = 0; i < all.length; i++) {
    for (let j = i + 1; j < all.length; j++) {
      const mean = KEYS.reduce((s, k) => s + oklabDistance(all[i][1].colors[k], all[j][1].colors[k]), 0) / KEYS.length;
      if (mean < 0.05) close.push([mean, all[i][0], all[j][0]]);
    }
  }
  console.log("\nnearly the same (mean OKLab distance of twelve colours below 0.05):");
  for (const [m, a, b] of close.sort((x, y) => x[0] - y[0])) console.log(`  ${m.toFixed(3)} ${a} / ${b}`);
  console.log("\nleft out, kb has the family:");
  for (const name of Object.keys(bundle.themes).filter((n) => !entries.some((x) => x.name === n))) console.log(`  ${name}: page ${resolve(bundle.themes[name], bundle.themes[name].terminal.background)}`);
}
