// Every text on a solid fill (the accent fill, and the status colours --err, --warn, --ok), measured in
// every registered theme at rest, hovered, pressed and focused. The ground and the ink of a state are what
// the stylesheets' own rules give it (the winning rule by specificity, then order), so a hover rule of a
// shared button class that repaints one half of the pair is caught. A disabled control is not measured
// (WCAG 1.4.3 leaves it out).

import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, parseHex, type ThemeDef } from "@kb/ui/themes/derive";

interface NodeFs {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(path: string, opts: { recursive: true }): string[];
}
// The web tsconfig has no Node types; these are the two Node calls the file makes.
const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): NodeFs } };
const fs = node.process.getBuiltinModule("node:fs");
const at = (rel: string): string => decodeURIComponent(new URL(rel, import.meta.url).pathname);

const registry = JSON.parse(fs.readFileSync(at("../../../crates/kb-code-server/themes/registry.json"), "utf8")) as { themes: ThemeDef[] };

const FILL = "var(--accent-fill)";
const INK = "var(--accent-fill-fg)";
const SIMPLE = /:not\([^()]*\)|::?[\w-]+(?:\([^()]*\))?|\.[\w-]+|\[[^\]]+\]|^[a-z][\w-]*/g;

interface Rule {
  where: string;
  /** The simple selectors of the element the rule paints. */
  own: string[];
  /** The rule also asks something of an ancestor or a sibling. */
  nested: boolean;
  weight: number;
  body: Map<string, string>;
}

function weigh(simple: string): number {
  if (simple.startsWith(":where(")) return 0;
  return /^(?:[a-z]|::)/.test(simple) ? 1 : 100;
}

/**
 * Rules inside an at-rule count as always on: a phone or a hover rule must keep the pair too. Forced
 * colours are left out: their system colours are not a theme's.
 */
function rulesOf(file: string): Rule[] {
  const css = fs
    .readFileSync(file, "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/@media \(forced-colors: active\) \{[\s\S]*?\n\}/g, "");
  return [...css.matchAll(/([^{};]+)\{([^{}]*)\}/g)].flatMap((m) => {
    const body = new Map<string, string>();
    for (const d of (m[2] ?? "").split(";")) {
      const colon = d.indexOf(":");
      if (colon !== -1) body.set(d.slice(0, colon).trim(), d.slice(colon + 1).trim());
    }
    return (m[1] ?? "").split(/,(?![^()]*\))/).map((s): Rule => {
      const compounds = s.trim().split(/\s*[>+~]\s*|\s+(?![^()]*\))/).map((c) => c.match(SIMPLE) ?? []);
      return {
        where: `${file.slice(file.lastIndexOf("/") + 1)}: ${s.trim()}`,
        own: compounds[compounds.length - 1] ?? [],
        nested: compounds.length > 1,
        weight: compounds.flat().reduce((n, x) => n + weigh(x), 0),
        body,
      };
    });
  });
}

const rules = [at("../../../ui/src/"), at("../")]
  .flatMap((dir) =>
    fs
      .readdirSync(dir, { recursive: true })
      .filter((f) => f.endsWith(".css") && !f.endsWith(".gen.css"))
      .sort()
      .map((f) => dir + f),
  )
  .flatMap(rulesOf)
  // A stable sort: equal weights keep the stylesheet's order, so the last match wins.
  .sort((a, b) => a.weight - b.weight);

const ground = (r: Rule): string | undefined => r.body.get("background") ?? r.body.get("background-color");

/** The value the cascade gives an element with these simple selectors. A rule that names none of the element's
 *  classes and depends on its surroundings (`.x button`) is somebody else's. */
function won(own: readonly string[], state: readonly string[], read: (r: Rule) => string | undefined): string | undefined {
  const has = new Set(["button", ...own, ...state]);
  const holds = (x: string): boolean => has.has(x) || (x.startsWith(":not(") && !has.has(x.slice(5, -1)));
  let value: string | undefined;
  for (const r of rules) {
    if (r.own.length === 0 || !r.own.every(holds)) continue;
    if (r.nested && !r.own.some((x) => own.includes(x))) continue;
    value = read(r) ?? value;
  }
  return value;
}

const CONTROLS: readonly (readonly string[])[] = [
  [".confirm__go"],
  [".cfg__save"],
  [".kb-hints__chip"],
  [".kb-ctxbar__cnt"],
  [".kb-mark"],
  [".capture-phone__submit"],
  [".slate-now__act", ".slate-now__act--primary"],
  [".slate-now__act", ".slate-now__act--cell", ".slate-now__act--primary"],
  [".kb-rsv__btn", ".kb-rsv__btn--primary"],
  [".inbox-answer__btn", ".inbox-answer__btn--send"],
  [".slates-row__foryou"],
  [".slate-card__to", ".is-you"],
  [".slate-composer__go"],
  [".kb-hub__new"],
  [".kb-hub__new", ".kb-hub__fab"],
  [".kb-hub__app-btn"],
  [".kb-hub__emptynew"],
  [".kb-cmdp__btn", ".kb-cmdp__btn--go"],
  [".tcs__btn", ".tcs__btn--primary"],
  [".kb-hubfind__mark"],
  [".kb-said__mark"],
  [".kb-chgv__btn", ".kb-chgv__btn--main"],
  [".kb-brws__btn", ".kb-brws__btn--main"],
  [".kb-launch__chip", '[aria-checked="true"]'],
  [".kb-launch__btn", ".kb-launch__btn--go"],
  [".kb-saved__day", ".kb-saved__day--on"],
  [".kb-saveans__btn", ".kb-saveans__btn--go"],
  [".kb-many__btn", ".kb-many__btn--send"],
  [".kb-reviewdoor__n"],
  [".kb-points__point", ".kb-points__point--on"],
  [".kb-ideas__btn", ".kb-ideas__btn--go"],
  [".kb-lib__add"],
  [".kb-lib__add", ".kb-lib__add--float"],
  [".kb-lists__go"],
  [".kb-memchk__yes"],
  [".kb-sp__go"],
];

const STATES: Readonly<Record<string, readonly string[]>> = {
  "at rest": [],
  hovered: [":hover"],
  pressed: [":hover", ":active"],
  focused: [":focus", ":focus-visible"],
};

describe("the solid accent fill, every control and state", () => {
  it("lists every control a stylesheet paints with the fill", () => {
    const fills = rules.filter((r) => ground(r) === FILL);
    expect(fills.length).toBeGreaterThan(0);
    for (const r of fills) {
      expect(CONTROLS.some((c) => r.own.every((x) => c.includes(x))), `${r.where} is not in CONTROLS`).toBe(true);
    }
  });

  it.each(CONTROLS.map((c) => [c.join(""), c] as const))("%s keeps the pair whole in every state", (_name, own) => {
    for (const [name, state] of Object.entries(STATES)) {
      expect(won(own, state, ground), `${name}: ground`).toBe(FILL);
      expect(won(own, state, (r) => r.body.get("color")), `${name}: ink`).toBe(INK);
      // Either would wash the label and its ground together.
      expect(won(own, state, (r) => r.body.get("opacity")) ?? "1", `${name}: opacity`).toBe("1");
      expect(won(own, state, (r) => r.body.get("filter")) ?? "none", `${name}: filter`).toBe("none");
    }
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s: the pair reads", (id, def) => {
    const { roles } = deriveTheme(def);
    const r = contrastRatio(parseHex(roles["accent-fill-fg"] ?? ""), parseHex(roles["accent-fill"] ?? ""));
    expect(r, `${id}: ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
  });
});

/** The status colours and the theme role each one is (tokens.css aliases them). */
const STATUS: Readonly<Record<string, string>> = {
  err: "red", danger: "red", red: "red",
  warn: "warn",
  ok: "green", success: "green", green: "green",
  info: "blue", blue: "blue",
};
/** Solid: the colour itself, or a mix that is mostly the colour. A tint under half is a surface with --ink on it. */
const SOLID = new RegExp(`^(?:var\\(--(?:${Object.keys(STATUS).join("|")})\\b|color-mix\\(in \\w+, var\\(--(?:${Object.keys(STATUS).join("|")})\\) (?:[5-9]\\d|100)%)`);
/** A dot, a meter's fill and a drawn shape hold no text. */
const MARK = /(?:dot|pulse|-fill|__shape|-panel__mark)(?:--[\w-]+|\.is-warn|\[data-tone="?\w+"?\])?$|__progress--done i$|__cells > i\[data-cell="\w+"\]$|::(?:before|after)$/;

const STATUS_TEXTS: readonly (readonly string[])[] = [
  [".detail__error"],
  [".confirm__go", ".is-danger"],
  [".dash__card-err"],
  [".settings__btn", ".settings__btn--sm", ".settings__btn--danger"],
  [".cp__banner", ".cp__banner--err"],
  [".cp__banner", ".cp__banner--warn"],
  [".cp__row-stale"],
  [".cp__row-action-danger"],
  [".kb-term-switcher__badge"],
  [".kb-term-switcher__count--badge", ".is-needs"],
];

describe("text on a solid status fill", () => {
  it("lists every text a stylesheet puts on one", () => {
    const states = new Set(Object.values(STATES).flat());
    for (const r of rules.filter((x) => SOLID.test(ground(x) ?? "") && !MARK.test(x.where))) {
      const own = r.own.filter((x) => !states.has(x) && !x.startsWith(":not("));
      expect(STATUS_TEXTS.some((c) => own.every((x) => c.includes(x))), `${r.where} is not in STATUS_TEXTS`).toBe(true);
    }
  });

  it.each(STATUS_TEXTS.map((c) => [c.join(""), c] as const))("%s wears --bg on the plain status colour", (_name, own) => {
    let solid = 0;
    for (const [name, state] of Object.entries(STATES)) {
      const plain = (v: string | undefined): string => (v ?? "").replace(/\s*!important$/, "");
      const fill = plain(won(own, state, ground));
      if (!SOLID.test(fill)) continue;
      solid += 1;
      expect(fill, `${name}: ground`).toMatch(/^var\(--[a-z]+\)$/);
      expect(plain(won(own, state, (r) => r.body.get("color"))), `${name}: ink`).toBe("var(--bg)");
    }
    expect(solid, "a state with a solid ground").toBeGreaterThan(0);
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s: --bg reads on every status colour", (id, def) => {
    const { roles } = deriveTheme(def);
    for (const role of new Set(Object.values(STATUS))) {
      const r = contrastRatio(parseHex(roles["bg"] ?? ""), parseHex(roles[role] ?? ""));
      expect(r, `${id}: --bg on --${role} = ${r.toFixed(2)}`).toBeGreaterThanOrEqual(FLOOR_TEXT);
    }
  });
});
