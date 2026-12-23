// The self-hosted faces: no font file ships twice under two names (each url is
// its own download), every upright family serves its weights from one file per
// subset, and every weight a stylesheet asks for is drawn at the weight one face
// per weight would give it. Source-text and byte checks, no browser.
import { describe, expect, it } from "vitest";

// Node's fs / crypto via `process.getBuiltinModule`, typed by hand: web/ carries no
// Node typings (same trick as tokens.palette.test.ts).
const node = globalThis as unknown as { process: { getBuiltinModule(name: string): unknown } };
const fs = node.process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL): Uint8Array;
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL, opts: { withFileTypes: true }): Array<{ name: string; isDirectory(): boolean }>;
};
const crypto = node.process.getBuiltinModule("node:crypto") as {
  createHash(algorithm: string): { update(bytes: Uint8Array): { digest(enc: "hex"): string } };
};

const at = (rel: string): URL => new URL(rel, import.meta.url);
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
const FONTS = at("../../public/fonts/");
const tokens = strip(fs.readFileSync(at("./tokens.css"), "utf8"));
/** The sheet the daemon serves on artifact hosts, out of this app's own font files. */
const house = strip(fs.readFileSync(at("../../../crates/kb-core/src/house_fonts.css"), "utf8"));

interface Face {
  family: string;
  style: string;
  lo: number;
  hi: number;
  file: string;
}

const faces: Face[] = [...tokens.matchAll(/@font-face\s*\{([^}]*)\}/g)].map((m) => {
  const get = (re: RegExp): string => re.exec(m[1])?.[1].trim() ?? "";
  const [lo, hi] = get(/font-weight:\s*([^;]+);/).split(/\s+/).map(Number);
  return {
    family: get(/font-family:\s*"([^"]+)"/),
    style: get(/font-style:\s*([^;]+);/),
    lo,
    hi: hi ?? lo,
    file: get(/url\(\/fonts\/([^)]+)\)/),
  };
});
const upright = (family: string, subset: string): Face[] =>
  faces.filter((f) => f.family === family && f.style === "normal" && f.file.endsWith(`-normal-${subset}.woff2`));

/** The weights each upright family is drawn at. A weight in between resolves to one of these. */
const DRAWN: Record<string, number[]> = {
  "Inter Tight": [300, 400, 500, 600, 700],
  "JetBrains Mono": [400, 500, 600, 700],
  "Source Serif 4": [400, 500, 600],
};

/** The weight the CSS font matching rules draw for `want`, given the ranges a family declares. */
function resolved(want: number, ranges: ReadonlyArray<{ lo: number; hi: number }>): number {
  if (ranges.some((r) => r.lo <= want && want <= r.hi)) return want;
  const up = ranges.filter((r) => r.lo > want).map((r) => r.lo).sort((a, b) => a - b);
  const down = ranges.filter((r) => r.hi < want).map((r) => r.hi).sort((a, b) => b - a);
  if (want > 500) return [...up, ...down][0];
  if (want < 400) return [...down, ...up][0];
  return [...up.filter((w) => w <= 500), ...down, ...up.filter((w) => w > 500)][0];
}

function walk(dir: URL, out: URL[] = []): URL[] {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (e.isDirectory()) walk(new URL(`${e.name}/`, dir), out);
    else if (/\.(css|ts|tsx)$/.test(e.name) && !/\.(test|spec)\./.test(e.name)) out.push(new URL(e.name, dir));
  }
  return out;
}

/** Every weight a rule of this app or of the shared ui/ asks for, with one file that asks for it. */
function weightsUsed(): Map<number, string> {
  const out = new Map<number, string>();
  const add = (raw: string, file: URL): void => {
    const v = raw.trim();
    if (v === "inherit") return;
    const n = v === "normal" ? 400 : v === "bold" ? 700 : Number(v);
    expect(Number.isInteger(n), `${file.pathname}: font-weight ${v}`).toBe(true);
    if (!out.has(n)) out.set(n, file.pathname);
  };
  for (const file of [...walk(at("../")), ...walk(at("../../../ui/src/"))]) {
    const raw = fs.readFileSync(file, "utf8");
    if (file.pathname.endsWith(".css")) {
      const css = strip(raw).replace(/@font-face\s*\{[^}]*\}/g, "");
      for (const m of css.matchAll(/font-weight:\s*([^;}!]+)/g)) add(m[1], file);
      for (const m of css.matchAll(/(?<![\w-])font:\s*(?:italic\s+)?(\d{3}|bold)\s/g)) add(m[1], file);
    } else {
      for (const m of raw.matchAll(/fontWeight\s*[:=]\s*[{"']*(\d{3}|bold)\b/g)) add(m[1], file);
    }
  }
  return out;
}

describe("shipped font files", () => {
  const files = fs
    .readdirSync(FONTS, { withFileTypes: true })
    .map((e) => e.name)
    .filter((n) => n.endsWith(".woff2"));
  const used = new Set(faces.map((f) => f.file));
  const houseUsed = new Set([...house.matchAll(/url\(\/_kb\/fonts\/([^)]+)\)/g)].map((m) => m[1]));

  it("no two have the same content, except a name only the daemon's own sheet asks for", () => {
    const byHash = new Map<string, string[]>();
    for (const f of files) {
      const h = crypto.createHash("sha256").update(fs.readFileSync(new URL(f, FONTS))).digest("hex");
      byHash.set(h, [...(byHash.get(h) ?? []), f]);
    }
    expect(byHash.size).toBeGreaterThan(0);
    for (const names of byHash.values()) {
      const counted = names.filter((n) => used.has(n) || !houseUsed.has(n));
      expect(counted.length, names.join(" = ")).toBeLessThanOrEqual(1);
    }
  });

  it("each is named by tokens.css or by the daemon's sheet, and every named file ships", () => {
    for (const f of files) expect(used.has(f) || houseUsed.has(f), f).toBe(true);
    for (const f of [...used, ...houseUsed]) expect(files, f).toContain(f);
  });
});

describe("declared weights", () => {
  it("one file per subset serves every weight of a variable face", () => {
    for (const subset of ["latin", "latin-ext"]) {
      for (const family of Object.keys(DRAWN)) {
        // JetBrains Mono 700 is a separate static file, latin only.
        const variable = upright(family, subset).filter((f) => !f.file.startsWith("JetBrainsMono-700-"));
        expect(new Set(variable.map((f) => f.file)).size, `${family} ${subset}`).toBe(1);
      }
    }
  });

  it("each weight in the stylesheets is drawn at the same weight as with one face per weight", () => {
    const used = weightsUsed();
    for (const w of [400, 500, 600, 700]) expect([...used.keys()]).toContain(w);
    for (const [family, drawn] of Object.entries(DRAWN)) {
      const declared = upright(family, "latin");
      expect(declared.length, family).toBeGreaterThan(0);
      const single = drawn.map((w) => ({ lo: w, hi: w }));
      for (const w of drawn) expect(resolved(w, declared), `${family} ${w}`).toBe(w);
      for (const [w, file] of used) {
        expect(resolved(w, declared), `${family} ${w} (${file})`).toBe(resolved(w, single));
      }
    }
  });
});
