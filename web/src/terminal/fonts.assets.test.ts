// BFONT — the committed terminal font assets and the workflow that makes them.
//
// Source-text and byte checks (node environment, no browser): every url() in
// tokens.css resolves to a real woff2, the generated faces keep the cell
// metrics of the 400 face (the deterministic stand-in for a browser cell probe:
// jsdom cannot lay text out, so the ratio the probe would measure is derived
// from the same numbers the build enforces), the supply-chain pins are present
// and the regen workflow stays on hosted runners with SHA-pinned actions.
import { describe, expect, it } from "vitest";
import { FALLBACK_CELL } from "./cellProbe";

// Node's fs via `process.getBuiltinModule` typed loosely: web/ carries no Node typings.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string): Uint8Array;
  readFileSync(path: string, enc: "utf8"): string;
  existsSync(path: string): boolean;
  statSync(path: string): { size: number };
};
const here = (rel: string): string => decodeURIComponent(new URL(rel, import.meta.url).pathname);
const FONTS = here("../../public/fonts/");
const text = (path: string): string => fs.readFileSync(path, "utf8");

interface Face {
  family: string;
  file: string;
  upm: number;
  advance: number;
  ascender: number;
  descender: number;
  lineGap: number;
  bytes: number;
  codepoints: number;
}
const metrics = JSON.parse(text(FONTS + "terminal-metrics.json")) as {
  schema: string;
  cellAdvanceEm: number;
  totalBytes: number;
  licenses: string[];
  faces: Face[];
};
const css = text(here("../styles/tokens.css"));
const jbm = metrics.faces.filter((f) => f.family === "JetBrains Mono");
const symbols = metrics.faces.filter((f) => f.family === "KB Terminal Symbols");

describe("tokens.css font urls", () => {
  const urls = [...css.matchAll(/url\(\/fonts\/([^)]+)\)/g)].map((m) => m[1]);

  it("references only files that exist and are woff2 (wOF2 magic)", () => {
    // One file per upright family and subset (6), the serif italic (2), the generated faces (5).
    expect(new Set(urls).size).toBe(13);
    for (const u of urls) {
      expect(fs.existsSync(FONTS + u), u).toBe(true);
      const head = fs.readFileSync(FONTS + u).slice(0, 4);
      expect(String.fromCharCode(...head), u).toBe("wOF2");
    }
  });

  it("declares every generated face", () => {
    for (const f of metrics.faces) expect(urls, f.file).toContain(f.file);
    expect(css).toMatch(/font-family: "JetBrains Mono";\s*font-style: normal;\s*font-weight: 700;/);
    expect(css).toMatch(/font-family: "JetBrains Mono";\s*font-style: italic;\s*font-weight: 400;/);
    expect(css).toMatch(/font-family: "JetBrains Mono";\s*font-style: italic;\s*font-weight: 700;/);
  });

  it("gives the two symbol files disjoint unicode-ranges, declared for normal and italic", () => {
    const rules = [...css.matchAll(/@font-face\s*\{[^}]*"KB Terminal Symbols"[^}]*\}/g)].map((m) => m[0]);
    expect(rules.length).toBe(4);
    const rangesOf = (file: string) => {
      const r = rules.find((x) => x.includes(file) && x.includes("font-style: normal")) ?? "";
      const spec = r.match(/unicode-range:\s*([^;]+);/)?.[1] ?? "";
      return spec.split(",").map((p) => {
        const [lo, hi] = p.trim().replace(/^U\+/i, "").split("-");
        return [parseInt(lo, 16), parseInt(hi ?? lo, 16)] as const;
      });
    };
    const a = rangesOf("KbTermSymbols-box.woff2");
    const b = rangesOf("KbTermSymbols-powerline.woff2");
    expect(a.length).toBeGreaterThan(0);
    expect(b.length).toBeGreaterThan(0);
    for (const [alo, ahi] of a) for (const [blo, bhi] of b) expect(ahi < blo || bhi < alo).toBe(true);
    for (const r of rules) expect(r).toMatch(/font-weight: 100 900;/);
    expect(rules.filter((r) => r.includes("font-style: italic")).length).toBe(2);
  });
});

describe("generated terminal faces", () => {
  it("every metrics entry matches the file on disk", () => {
    expect(metrics.schema).toBe("kb-terminal-fonts/1");
    for (const f of metrics.faces) {
      expect(fs.statSync(FONTS + f.file).size, f.file).toBe(f.bytes);
      expect(f.codepoints, f.file).toBeGreaterThan(0);
    }
  });

  it("adds at most 160 KB of woff2", () => {
    const total = metrics.faces.reduce((n, f) => n + fs.statSync(FONTS + f.file).size, 0);
    expect(total).toBe(metrics.totalBytes);
    expect(total).toBeLessThanOrEqual(160 * 1000);
  });

  it("keeps one set of cell metrics across the new JetBrains Mono faces (equality with the 400 face is a build gate)", () => {
    expect(jbm.length).toBe(3);
    const ref = jbm[0];
    for (const f of jbm) {
      for (const k of ["upm", "advance", "ascender", "descender", "lineGap"] as const) {
        expect(f[k], `${f.file} ${k}`).toBe(ref[k]);
      }
    }
    // The cell the probe measures: advance per em (the probe's cellW).
    expect(ref.advance / ref.upm).toBeCloseTo(FALLBACK_CELL.cellW, 5);
    expect(ref.advance / ref.upm).toBeCloseTo(metrics.cellAdvanceEm, 5);
  });

  it("never lets a symbol glyph advance past 0.6 em", () => {
    expect(symbols.length).toBeGreaterThan(0);
    for (const f of symbols) {
      expect(f.advance / f.upm, f.file).toBeLessThanOrEqual(metrics.cellAdvanceEm + 1 / f.upm);
    }
  });

  it("ships a licence text for every source and lists them in the metrics file", () => {
    expect(metrics.licenses.some((l) => /ofl/i.test(l))).toBe(true);
    expect(metrics.licenses.some((l) => /^NerdFontsSymbols-/.test(l))).toBe(true);
    for (const l of metrics.licenses) expect(fs.existsSync(FONTS + "licenses/" + l), l).toBe(true);
  });
});

describe("supply chain", () => {
  it("fonts.lock pins every archive by sha256", () => {
    const rows = text(FONTS + "fonts.lock")
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith("#"));
    expect(rows.length).toBe(2);
    for (const row of rows) {
      const [name, url, sha] = row.split(/\s+/);
      expect(name).toMatch(/^[A-Za-z0-9._-]+$/);
      expect(url).toMatch(/^https:\/\/github\.com\/(JetBrains\/JetBrainsMono|ryanoasis\/nerd-fonts)\/releases\/download\/v\d/);
      expect(sha, name).toMatch(/^[0-9a-f]{64}$/);
    }
  });

  it("requirements-fonts.txt pins every package with hashes", () => {
    const req = text(FONTS + "requirements-fonts.txt");
    for (const pkg of ["fonttools", "brotli"]) {
      expect(req).toMatch(new RegExp(`^${pkg}==\\d+\\.\\d+(\\.\\d+)? \\\\\\n\\s+--hash=sha256:[0-9a-f]{64}`, "m"));
    }
  });

  it("the fonts-regen workflow uses only hosted runners and SHA-pinned actions", () => {
    const wf = text(here("../../../.github/workflows/fonts-regen.yml"));
    expect(wf).not.toMatch(/self-hosted/);
    expect(wf).not.toMatch(/runs-on:\s*(?!\s|ubuntu-latest\b)/);
    const uses = [...wf.matchAll(/^\s*-?\s*uses:\s*(\S+)/gm)].map((m) => m[1]);
    expect(uses.length).toBeGreaterThan(0);
    for (const u of uses) expect(u, u).toMatch(/@[0-9a-f]{40}$/);
    expect(wf).toMatch(/--require-hashes/);
    expect(wf).toContain("HEAD_REF: ${{ github.event.pull_request.head.ref || github.ref_name }}");
    expect(wf).not.toMatch(/run:[^\n]*\$\{\{\s*github\.(event\.pull_request\.head\.ref|head_ref|ref_name)/);
  });
});
