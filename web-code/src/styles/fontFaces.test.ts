// The self-hosted faces: no font file ships twice under two names (each url is
// its own download), each family serves its weights from one file per subset, and
// every weight a stylesheet asks for is drawn at the weight one face per weight
// would give it. Mirrors web/src/styles/fontFaces.test.ts.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const at = (rel: string): URL => new URL(rel, import.meta.url);
const strip = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
const FONTS = at("../../public/fonts/");
const tokens = strip(readFileSync(at("./tokens.css"), "utf8"));

interface Face {
  family: string;
  lo: number;
  hi: number;
  file: string;
}

const faces: Face[] = [...tokens.matchAll(/@font-face\s*\{([^}]*)\}/g)].map((m) => {
  const get = (re: RegExp): string => re.exec(m[1])?.[1].trim() ?? "";
  const [lo, hi] = get(/font-weight:\s*([^;]+);/).split(/\s+/).map(Number);
  return {
    family: get(/font-family:\s*"([^"]+)"/),
    lo,
    hi: hi ?? lo,
    file: get(/url\(\/fonts\/([^)]+)\)/),
  };
});

/** The weights each family is drawn at. A weight in between resolves to one of these. */
const DRAWN: Record<string, number[]> = {
  "Inter Tight": [400, 500, 600, 700],
  "JetBrains Mono": [400, 500, 600],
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
  for (const e of readdirSync(dir, { withFileTypes: true })) {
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
    const raw = readFileSync(file, "utf8");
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

describe("self-hosted fonts", () => {
  const files = readdirSync(FONTS).filter((n) => n.endsWith(".woff2"));

  it("ships each file once, and exactly the files tokens.css names", () => {
    const hashes = files.map((f) => createHash("sha256").update(readFileSync(new URL(f, FONTS))).digest("hex"));
    expect(new Set(hashes).size).toBe(files.length);
    expect([...files].sort()).toEqual([...new Set(faces.map((f) => f.file))].sort());
  });

  it("serves every weight of a family from one file per subset", () => {
    for (const family of Object.keys(DRAWN)) {
      for (const subset of ["latin", "latin-ext"]) {
        const own = faces.filter((f) => f.family === family && f.file.endsWith(`-normal-${subset}.woff2`));
        expect(new Set(own.map((f) => f.file)).size, `${family} ${subset}`).toBe(1);
      }
    }
  });

  it("draws each weight in the stylesheets at the same weight as with one face per weight", () => {
    const used = weightsUsed();
    for (const w of [400, 500, 600, 700]) expect([...used.keys()]).toContain(w);
    for (const [family, drawn] of Object.entries(DRAWN)) {
      const declared = faces.filter((f) => f.family === family && f.file.endsWith("-normal-latin.woff2"));
      expect(declared.length, family).toBeGreaterThan(0);
      const single = drawn.map((w) => ({ lo: w, hi: w }));
      for (const w of drawn) expect(resolved(w, declared), `${family} ${w}`).toBe(w);
      for (const [w, file] of used) {
        expect(resolved(w, declared), `${family} ${w} (${file})`).toBe(resolved(w, single));
      }
    }
  });
});
