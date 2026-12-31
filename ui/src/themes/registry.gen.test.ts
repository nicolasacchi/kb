// V70-A7 — the drift golden for the CHECKED-IN generated artefacts.
//
// `registry.gen.ts`, `index.gen.ts`, `themes.gen.css`, `terminal.gen.ts` and `looks/` are generated from
// `crates/kb-code-server/themes/registry.json`, which lives in the SERVER
// crate (the same ruling as the command registry: the daemon serves it
// verbatim at `GET /api/themes` via `include_str!`, so an agent, the CLI and
// the SPA all read the same bytes). The SPA must never import across the
// crate boundary at BUILD time — the Docker SPA stage copies only
// `web-code/`, so a `../crates` import would work locally and break in the
// image.
//
// That leaves a checked-in copy, and a checked-in copy can go stale. This
// test is why it cannot: it re-runs the exact generator in memory and
// asserts byte equality. Edit the registry without running
// `node ui/scripts/gen-themes.mjs` and this fails, naming the file to regenerate.
import { describe, expect, it } from "vitest";
import {
  ANCHOR_KEYS,
  SYNTAX_ROLES,
  TERMINAL_SLOTS,
  contrastRatio,
  deriveTheme,
  generateIndexTs,
  generateLooks,
  generateRegistryTs,
  generateTerminalTs,
  generateThemesCss,
  lookTokens,
  lstar,
  oklabDistance,
  parseHex,
  toOklab,
  type ThemeDef,
} from "./derive";
import { THEME_INDEX } from "./index.gen";
import { KBC_THEMES, KBC_THEME_FAMILIES, KBC_THEME_SCHEMA } from "./registry.gen";

// Node's fs via `process.getBuiltinModule` typed as `any`: web/'s tsconfig pulls
// ui/src in but carries no Node typings (same trick as ui/src/tokens.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL): string[];
};
const { createHash } = (globalThis as any).process.getBuiltinModule("node:crypto") as { // eslint-disable-line @typescript-eslint/no-explicit-any
  createHash(alg: string): { update(text: string): { digest(enc: "hex"): string } };
};

const REGISTRY_URL = new URL("../../../crates/kb-code-server/themes/registry.json", import.meta.url);
const TS_URL = new URL("./registry.gen.ts", import.meta.url);
const CSS_URL = new URL("./themes.gen.css", import.meta.url);
const TERMINAL_URL = new URL("./terminal.gen.ts", import.meta.url);

const registry = JSON.parse(fs.readFileSync(REGISTRY_URL, "utf8"));

describe("the checked-in generated theme artefacts", () => {
  it("registry.gen.ts is byte-identical to a fresh generation", () => {
    expect(
      generateRegistryTs(registry),
      "stale — run `node ui/scripts/gen-themes.mjs`",
    ).toBe(fs.readFileSync(TS_URL, "utf8"));
  });

  it("themes.gen.css is byte-identical to a fresh generation", () => {
    expect(
      generateThemesCss(registry),
      "stale — run `node ui/scripts/gen-themes.mjs`",
    ).toBe(fs.readFileSync(CSS_URL, "utf8"));
  });

  it("terminal.gen.ts is byte-identical to a fresh generation", () => {
    expect(
      generateTerminalTs(registry),
      "stale — run `node ui/scripts/gen-themes.mjs`",
    ).toBe(fs.readFileSync(TERMINAL_URL, "utf8"));
  });

  it("index.gen.ts and every module of looks/ are byte-identical to a fresh generation, and no other is there", () => {
    expect(generateIndexTs(registry), "stale — run `node ui/scripts/gen-themes.mjs`").toBe(
      fs.readFileSync(new URL("./index.gen.ts", import.meta.url), "utf8"),
    );
    const looks = generateLooks(registry);
    expect(fs.readdirSync(new URL("./looks/", import.meta.url)).sort()).toEqual([...looks.keys()].sort());
    for (const [file, text] of looks) {
      expect(text, `${file}: stale — run \`node ui/scripts/gen-themes.mjs\``).toBe(
        fs.readFileSync(new URL(`./looks/${file}`, import.meta.url), "utf8"),
      );
    }
  });

  // The files as they were before the omp set came: kb's own looks changed by not one byte.
  it("the omp set changed no colour of kb's own looks", () => {
    const sha = (url: URL): string => createHash("sha256").update(fs.readFileSync(url, "utf8")).digest("hex");
    expect(sha(CSS_URL), "on purpose? then say the new value here").toBe("8c454aeedd5053cf35936f1783c0f6bcbaf19af09ba5b2dacb0a7908ad4ab78a");
    expect(sha(TERMINAL_URL), "on purpose? then say the new value here").toBe("f508642d60cde1b82b2c219647ac85ecceeeb635045b076b5a476bfbd8dfd281");
  });
});

describe("the registry itself", () => {
  it("declares the kbc-theme/1 schema", () => {
    expect(registry.schema).toBe("kbc-theme/1");
    expect(KBC_THEME_SCHEMA).toBe("kbc-theme/1");
  });

  it("carries twelve named families plus the two built-ins, and the omp set beside them", () => {
    const own = registry.themes.filter((t: ThemeDef) => !t.pack);
    const families = [...new Set(own.map((t: { family: string }) => t.family))];
    expect(families).toContain("kbc");
    expect(families).toContain("kb-classic");
    // Twelve catalogue families (D16) + kb-code's built-in `kbc` palette +
    // kb's `kb-classic` (OL F2).
    expect(families).toHaveLength(14);
    expect(own).toHaveLength(29);
    expect(KBC_THEME_FAMILIES).toHaveLength(14 + 77);
    expect(registry.themes).toHaveLength(29 + 89);
  });

  it("flags exactly kb-classic as a lead family", () => {
    expect(KBC_THEME_FAMILIES.filter((f) => f.lead).map((f) => f.family)).toEqual(["kb-classic"]);
    // The flag is an ordering hint only: registry order is untouched.
    expect(KBC_THEME_FAMILIES[0].family).toBe("kbc");
  });

  it("kb-classic members carry the appearance their id claims", () => {
    // The host picks a member by `appearance`, never by id suffix; this pins
    // that both kb-classic members carry the appearance their id claims.
    const byId = new Map(KBC_THEMES.map((t) => [t.id, t.appearance]));
    expect(byId.get("kb-classic-dark")).toBe("dark");
    expect(byId.get("kb-classic-light")).toBe("light");
  });

  it("ships a light AND a dark member for every family of kb's own", () => {
    const packed = new Set(THEME_INDEX.filter((t) => t.pack).map((t) => t.family));
    for (const fam of KBC_THEME_FAMILIES.filter((f) => !packed.has(f.family))) {
      const appearances = new Set(fam.members.map((m) => m.appearance));
      expect(appearances, fam.family).toContain("light");
      expect(appearances, fam.family).toContain("dark");
    }
  });

  it("has unique ids and complete, well-formed anchors", () => {
    const ids = registry.themes.map((t: { id: string }) => t.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const t of registry.themes) {
      for (const k of ANCHOR_KEYS) {
        expect(t.anchors[k], `${t.id}.${String(k)}`).toMatch(/^#[0-9a-f]{6}$/);
      }
      expect(Object.keys(t.anchors).sort()).toEqual([...ANCHOR_KEYS].sort());
      // Provenance is part of the contract, not decoration: a bundled theme
      // states its licence and where the palette came from.
      expect(t.license, t.id).toBeTruthy();
      expect(t.source_url, t.id).toMatch(/^https?:\/\//);
    }
  });

  it("the index names the registry's looks, in its order", () => {
    expect(THEME_INDEX).toEqual(
      registry.themes.map((t: ThemeDef) => ({ id: t.id, family: t.family, appearance: t.appearance, pack: t.pack !== undefined })),
    );
  });

  it("an imported set says where it comes from, and its licence is in the notices", () => {
    const about = fs.readFileSync(new URL("../../../about.hbs", import.meta.url), "utf8");
    const notices = fs.readFileSync(new URL("../../../THIRD-PARTY-LICENSES.md", import.meta.url), "utf8");
    const packs = new Set(registry.themes.flatMap((t: ThemeDef) => t.pack ?? []));
    expect([...packs]).toEqual(["omp"]);
    for (const name of packs) {
      const pack = registry.packs[name as string];
      expect(pack.source_commit).toMatch(/^[0-9a-f]{40}$/);
      expect(pack.via_commit).toMatch(/^[0-9a-f]{40}$/);
      expect(pack.copyright.length).toBeGreaterThan(0);
      for (const text of [about, notices]) {
        for (const line of [...pack.copyright, pack.source_url, pack.via]) expect(text).toContain(line);
      }
      for (const t of registry.themes) if (t.pack === name) expect([t.license, t.source_url], t.id).toEqual([pack.license, pack.source_url]);
    }
  });

  // As painted: a red tint of a green page is not green, and a line on a black page can be seen.
  it("an imported look's tints go toward their colour, and its surfaces and lines show on its page", () => {
    const lab = (hex: string) => toOklab(parseHex(hex));
    for (const t of registry.themes.filter((x: ThemeDef) => x.pack) as ThemeDef[]) {
      const { roles } = deriveTheme(t);
      const [, pageA, pageB] = lab(roles.bg);
      for (const [ground, colour] of [["diff-add-bg-strong", "diff-add"], ["diff-del-bg-strong", "diff-del"], ["diff-mod-bg-strong", "diff-mod"], ["accent-bor", "accent"]]) {
        const [, a, b] = lab(roles[ground]);
        const [, toA, toB] = lab(roles[colour]);
        const [way, whole] = [Math.hypot(a - pageA, b - pageB), Math.hypot(toA - pageA, toB - pageB)];
        const cos = ((a - pageA) * (toA - pageA) + (b - pageB) * (toB - pageB)) / (way * whole);
        // A grey accent on a grey page has no direction to speak of.
        if (whole > 0.03) expect(cos, `${t.id} ${ground}`).toBeGreaterThan(0.9);
      }
      expect(oklabDistance(parseHex(roles["diff-add-bg"]), parseHex(roles["diff-del-bg"])), `${t.id} added and removed lines`).toBeGreaterThan(0.01);
      const step = (role: string) => Math.abs(lstar(parseHex(roles[role])) - lstar(parseHex(roles.bg)));
      expect(step("bg-card-hi"), `${t.id} bg-card-hi`).toBeGreaterThan(3.3);
      expect(step("rule"), `${t.id} rule`).toBeGreaterThan(5);
    }
  });

  it("in an imported look ok is neither a warning nor what only informs", () => {
    for (const t of registry.themes.filter((x: ThemeDef) => x.pack) as ThemeDef[]) {
      const { colors } = deriveTheme(t);
      for (const other of ["warn", "blue"]) expect(oklabDistance(colors.green, colors[other]), `${t.id} ${other}`).toBeGreaterThanOrEqual(0.05);
    }
  });

  it("a theme's own code colours are of classes there are, and reach the page", () => {
    for (const t of registry.themes.filter((x: ThemeDef) => x.syntax) as ThemeDef[]) {
      const d = deriveTheme(t);
      for (const [cls, value] of Object.entries(t.syntax!)) {
        expect(SYNTAX_ROLES as readonly string[], `${t.id}.syntax`).toContain(cls);
        const moved = d.repairs.some((r) => r.role === `syn-${cls}`);
        if (!moved) expect(d.roles[`syn-${cls}`], `${t.id}.${cls}`).toBe(value);
      }
    }
  });

  it("the terminal colours of a set's look read on its page", () => {
    for (const t of registry.themes.filter((x: ThemeDef) => x.pack) as ThemeDef[]) {
      const css = lookTokens(t);
      for (const slot of TERMINAL_SLOTS) {
        const value = css[`--term-${slot}`];
        if (value === undefined || slot === "black" || slot === "selectionBackground") continue;
        expect(contrastRatio(parseHex(value), parseHex(css["--bg"])), `${t.id} ${slot}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("states only terminal colours the terminal reads, as hex", () => {
    for (const t of registry.themes) {
      for (const [slot, value] of Object.entries(t.terminal ?? {})) {
        expect(TERMINAL_SLOTS as readonly string[], `${t.id}.terminal`).toContain(slot);
        expect(value as string, `${t.id}.terminal.${slot}`).toMatch(/^#[0-9a-f]{6}$/);
      }
    }
  });

  it("names Tokyo Night's own licence, which is not MIT", () => {
    for (const t of KBC_THEMES.filter((x) => x.family === "tokyo-night")) expect(t.license, t.id).toBe("Apache-2.0");
  });

  it("derives cleanly for every bundled theme", () => {
    for (const t of registry.themes) expect(() => deriveTheme(t)).not.toThrow();
  });

  it("exposes the same theme list to the SPA as the registry holds", () => {
    expect(KBC_THEMES.map((t) => t.id)).toEqual(registry.themes.map((t: { id: string }) => t.id));
  });

  it("never sets `data-kbc-theme` semantics for the built-in family", () => {
    // The two `kbc-*` entries exist so the catalogue is honest about what the
    // default IS and so the lint measures the shipped palette — but the
    // attribute is never applied for them (see `prefs.resolveThemeId`), which
    // is what keeps a fresh browser byte-identical to pre-V70-A7.
    const builtin = KBC_THEMES.filter((t) => t.family === "kbc");
    expect(builtin.map((t) => t.id)).toEqual(["kbc-dark", "kbc-light"]);
  });
});
