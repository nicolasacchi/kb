import { describe, expect, it } from "vitest";
import { contrastRatio, lookTokens, parseHex, toOklch, type Registry } from "@kb/ui/themes/derive";
import { KBC_THEMES } from "@kb/ui/themes/registry.gen";
import { deriveAnsi } from "./ansi";
import { readTheme, type TokenSource } from "./theme";

const tokens = (map: Record<string, string>): TokenSource => ({ getPropertyValue: (n: string) => map[n] ?? "" });

const KEYS = [
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite",
] as const;
const HEX = /^#[0-9a-f]{6}$/;

function hueDist(a: number, b: number): number {
  const d = Math.abs(a - b) % 360;
  return d > 180 ? 360 - d : d;
}

function check(label: string, src: TokenSource, bg: string, fg: string): void {
  const a = deriveAnsi(src, bg, fg);
  expect(a, label).not.toBeNull();
  if (!a) return;
  expect(Object.keys(a).sort(), label).toEqual([...KEYS].sort());
  const bgRgb = parseHex(bg);
  for (const k of KEYS) {
    expect(a[k], `${label} ${k}`).toMatch(HEX);
    if (k !== "black") {
      expect(contrastRatio(parseHex(a[k]), bgRgb), `${label} ${k} ${a[k]} on ${bg}`).toBeGreaterThanOrEqual(4.5);
    }
  }
  const hues = (["red", "green", "blue", "yellow"] as const).map((k) => toOklch(parseHex(a[k])).h);
  for (let i = 0; i < hues.length; i++) {
    for (let j = i + 1; j < hues.length; j++) {
      expect(hueDist(hues[i], hues[j]), `${label} hue ${i}/${j}`).toBeGreaterThanOrEqual(20);
    }
  }
}

function themeBlocks(): Map<string, Record<string, string>> {
  const fs = (globalThis as unknown as {
    process: { getBuiltinModule(n: string): { readFileSync(p: URL, e: string): string } };
  }).process.getBuiltinModule("node:fs");
  const css = fs.readFileSync(new URL("../../../ui/src/themes/themes.gen.css", import.meta.url), "utf8");
  const out = new Map<string, Record<string, string>>();
  const re = /\[data-kbc-theme="([^"]+)"\]\s*\{([^}]*)\}/g;
  for (let m = re.exec(css); m; m = re.exec(css)) {
    const vars: Record<string, string> = {};
    for (const d of m[2].matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g)) vars[d[1]] = d[2].trim();
    out.set(m[1], vars);
  }
  // The looks that are not in the sheet: what their modules hold.
  const registry = JSON.parse(fs.readFileSync(new URL("../../../crates/kb-code-server/themes/registry.json", import.meta.url), "utf8")) as Registry;
  for (const t of registry.themes) if (t.pack) out.set(t.id, lookTokens(t));
  return out;
}

describe("deriveAnsi", () => {
  it("every registered theme gets 16 legible, distinct colours", () => {
    const blocks = themeBlocks();
    expect(blocks.size).toBe(KBC_THEMES.length);
    for (const t of KBC_THEMES) {
      const v = blocks.get(t.id);
      expect(v, t.id).toBeDefined();
      if (!v) continue;
      check(t.id, tokens(v), v["--bg"], v["--ink"]);
    }
  });

  it("the palette a terminal gets in every theme is legible, a theme's own colours included", () => {
    for (const [id, v] of themeBlocks()) {
      const t = readTheme(null, tokens(v));
      for (const k of KEYS) {
        if (v[`--term-${k}`]) expect(t[k], `${id} ${k}`).toBe(v[`--term-${k}`]);
        if (k !== "black") expect(contrastRatio(parseHex(t[k]!), parseHex(v["--bg"])), `${id} ${k}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("on a Profile's own ground a theme's colour that cannot be read there gives way", () => {
    const v = { "--bg": "#101014", "--ink": "#eeeeee", "--red": "#e06060", "--term-red": "#ffd0d0", "--term-black": "#000000" };
    expect(readTheme(null, tokens(v)).red).toBe("#ffd0d0");
    const onWhite = readTheme({ background: "#ffffff", foreground: "#111111" }, tokens(v));
    expect(contrastRatio(parseHex(onWhite.red!), parseHex("#ffffff"))).toBeGreaterThanOrEqual(4.5);
    expect(onWhite.black).toBe("#000000");
  });

  it("covers the built-in dark and light values", () => {
    check("dark", tokens({ "--red": "#d77a6a", "--green": "#7fc08a", "--blue": "#7aa2e8" }), "#0c0c0e", "#eeeeee");
    check("light", tokens({ "--red": "#954131", "--green": "#3f7a47", "--blue": "#35609c" }), "#ecebe5", "#1a1a1c");
  });

  it("is deterministic", () => {
    const src = tokens({ "--red": "#d77a6a", "--green": "#7fc08a", "--blue": "#7aa2e8" });
    expect(deriveAnsi(src, "#0c0c0e", "#eeeeee")).toEqual(deriveAnsi(src, "#0c0c0e", "#eeeeee"));
  });

  it("falls back to fixed hues with only a background and ink", () => {
    check("fallback-dark", tokens({}), "#101014", "#e8e8e8");
    check("fallback-light", tokens({}), "#f4f4f0", "#1c1c1c");
  });

  it("a non-hex colour token falls back instead of throwing", () => {
    const a = deriveAnsi(tokens({ "--red": "rgb(200, 10, 10)", "--green": "nope", "--blue": "#7aa2e8" }), "#101014", "#e8e8e8");
    expect(a).not.toBeNull();
    expect(a?.red).toMatch(HEX);
  });

  it("returns null when the background or foreground is not a hex colour", () => {
    expect(deriveAnsi(tokens({}), "rgb(0, 0, 0)", "#ffffff")).toBeNull();
    expect(deriveAnsi(tokens({}), "#000000", "")).toBeNull();
  });

  it("bright colours move away from the background: lighter on dark, darker on light", () => {
    const dark = deriveAnsi(tokens({ "--red": "#e06060", "--green": "#60c060", "--blue": "#6080e0" }), "#101010", "#eeeeee");
    const light = deriveAnsi(tokens({ "--red": "#a03030", "--green": "#307030", "--blue": "#304fa0" }), "#ffffff", "#111111");
    expect(dark && light).toBeTruthy();
    if (!dark || !light) return;
    expect(toOklch(parseHex(dark.brightRed)).l).toBeGreaterThan(toOklch(parseHex(dark.red)).l);
    expect(toOklch(parseHex(light.brightRed)).l).toBeLessThan(toOklch(parseHex(light.red)).l);
  });

  it("repair is bounded: a mid-grey background still terminates, at the best reachable contrast", () => {
    const bg = "#808080";
    const a = deriveAnsi(tokens({ "--red": "#808080", "--green": "#808080", "--blue": "#808080" }), bg, "#808080");
    expect(a).not.toBeNull();
    if (!a) return;
    const bgRgb = parseHex(bg);
    // The walk heads away from the background; its greyscale extreme is the floor the repair may fall back to.
    const light = toOklch(bgRgb).l > 0.6;
    const extreme = contrastRatio(parseHex(light ? "#000000" : "#ffffff"), bgRgb);
    const want = Math.min(4.5, extreme);
    for (const k of KEYS) {
      expect(a[k]).toMatch(HEX);
      if (k === "black") continue;
      expect(contrastRatio(parseHex(a[k]), bgRgb), `${k} ${a[k]}`).toBeGreaterThanOrEqual(want - 0.01);
    }
  });

  it("a theme reusing one colour for red and green keeps them apart, the second from the fixed hue", () => {
    const same = "#d77a6a";
    const a = deriveAnsi(tokens({ "--red": same, "--green": same, "--blue": "#7aa2e8" }), "#0c0c0e", "#eeeeee");
    expect(a).not.toBeNull();
    if (!a) return;
    const red = toOklch(parseHex(a.red)).h;
    const green = toOklch(parseHex(a.green)).h;
    expect(hueDist(red, green)).toBeGreaterThanOrEqual(20);
    // red keeps the theme's own hue; green is the fallback (145), not the shared one.
    expect(hueDist(red, toOklch(parseHex(same)).h)).toBeLessThan(15);
    expect(hueDist(green, 145)).toBeLessThan(20);
  });

  it("the palette follows the background: same tokens, different panel colour, repaired each time", () => {
    const src = tokens({ "--red": "#d77a6a", "--green": "#7fc08a", "--blue": "#7aa2e8" });
    const a = deriveAnsi(src, "#0c0c0e", "#eeeeee");
    const b = deriveAnsi(src, "#3a3a46", "#eeeeee");
    expect(a && b).toBeTruthy();
    if (!a || !b) return;
    expect(b).not.toEqual(a);
    check("slider-low", src, "#0c0c0e", "#eeeeee");
    check("slider-high", src, "#3a3a46", "#eeeeee");
  });
});
