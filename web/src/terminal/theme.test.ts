import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, parseHex, toOklch, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";
import { readTheme, type TokenSource } from "./theme";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const registry = JSON.parse(
  fs.readFileSync(decodeURIComponent(new URL("../../../crates/kb-code-server/themes/registry.json", import.meta.url).pathname), "utf8"),
) as { themes: ThemeDef[] };

const tokens = (map: Record<string, string>): TokenSource => ({ getPropertyValue: (n: string) => map[n] ?? "" });

/** A colour as it is painted over `under`: the light theme's `--accent-bor` is translucent. */
function painted(color: string, under: Rgb): Rgb {
  const m = /^rgba\(\s*(\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\s*\)$/.exec(color);
  if (!m) return parseHex(color);
  const a = Number(m[4]);
  const over = (i: number, u: number): number => Number(m[i]) * a + u * (1 - a);
  return { r: over(1, under.r), g: over(2, under.g), b: over(3, under.b) };
}

const DARK = {
  "--bg-panel-2": " #0c0c0e ",
  "--ink": "#eeeeee",
  "--accent": "#6657f5",
  "--accent-bor": "#3a3870",
};
const LIGHT = {
  "--bg-panel-2": "#ecebe5",
  "--ink": "#1a1a1c",
  "--accent": "#6150ee",
  "--accent-bor": "rgba(102, 87, 245, 0.28)",
};

const BASE_KEYS = ["background", "foreground", "cursor", "cursorAccent", "selectionBackground", "selectionInactiveBackground", "selectionForeground"];
const ANSI_KEYS = [
  "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
  "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite",
];

describe("readTheme", () => {
  it("builds the whole theme from tokens, including selection, inactive selection and cursorAccent", () => {
    const t = readTheme(null, tokens(DARK));
    expect(t).toEqual(
      expect.objectContaining({
        background: "#0c0c0e",
        foreground: "#eeeeee",
        cursor: "#6657f5",
        cursorAccent: "#0c0c0e",
        selectionBackground: "#3a3870",
      }),
    );
    expect(Object.keys(t).sort()).toEqual([...BASE_KEYS, ...ANSI_KEYS].sort());
    for (const k of ANSI_KEYS) expect(t[k as keyof typeof t]).toMatch(/^#[0-9a-f]{6}$/);
  });

  it("the ANSI colours are judged against the EFFECTIVE background (a Profile background wins)", () => {
    const t = readTheme({ background: "#ffffff" }, tokens({ ...DARK, "--red": "#e06060", "--green": "#60c060", "--blue": "#6080e0" }));
    const white = parseHex("#ffffff");
    for (const k of ["red", "green", "blue", "brightRed", "yellow", "white", "brightBlack"] as const) {
      expect(contrastRatio(parseHex(t[k] as string), white), k).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("a light theme and a dark theme get different ANSI sets", () => {
    const d = readTheme(null, tokens(DARK));
    const l = readTheme(null, tokens(LIGHT));
    expect(l.red).not.toBe(d.red);
    expect(l.brightWhite).not.toBe(d.brightWhite);
  });

  it("a Profile palette's unknown ANSI keys stay dropped", () => {
    const t = readTheme({ red: "#ff0000", brightBlack: "#123456" }, tokens(DARK));
    expect(t.red).not.toBe("#ff0000");
    expect(t.brightBlack).not.toBe("#123456");
  });

  it("follows the light tokens (a visible selection on light)", () => {
    const t = readTheme(null, tokens(LIGHT));
    expect(t.background).toBe("#ecebe5");
    expect(t.selectionBackground).toBe("rgba(102, 87, 245, 0.28)");
  });

  // A Find hit is the selection of a terminal without the keyboard: the focus is in the Find box.
  describe("a Find hit shows, and selected text reads, in every theme", () => {
    for (const def of registry.themes) {
      it(def.id, () => {
        const { roles } = deriveTheme(def);
        const t = readTheme(null, { getPropertyValue: (n: string) => roles[n.slice(2)] ?? "" });
        const ground = parseHex(t.background!);
        const hit = parseHex(t.selectionInactiveBackground!);
        const text = parseHex(t.selectionForeground!);
        expect(contrastRatio(text, hit), "text on the hit").toBeGreaterThanOrEqual(FLOOR_TEXT);
        expect(contrastRatio(text, painted(t.selectionBackground!, ground)), "text on a focused selection").toBeGreaterThanOrEqual(FLOOR_TEXT);
        // 3:1, or all that text at 4.5:1 leaves: white on the hit is then at its limit.
        const stands = contrastRatio(hit, ground);
        expect(stands, "the hit on the ground").toBeGreaterThanOrEqual(2);
        if (stands < 3) expect(contrastRatio(parseHex("#ffffff"), hit), "no room for more").toBeLessThan(FLOOR_TEXT + 0.15);
        // It is the accent, not a grey of the same weight.
        expect(toOklch(hit).c, "the hit's colour").toBeGreaterThan(toOklch(parseHex(roles.accent!)).c / 2);
      });
    }
  });

  it("the Profile palette overrides background, foreground and cursor only; selection stays token-driven", () => {
    const t = readTheme({ background: "#000000", foreground: "#ffffff", cursor: "#ff0000", selectionBackground: "#123456", junk: 1 }, tokens(DARK));
    expect(t.background).toBe("#000000");
    expect(t.foreground).toBe("#ffffff");
    expect(t.cursor).toBe("#ff0000");
    expect(t.cursorAccent).toBe("#000000");
    expect(t.selectionBackground).toBe("#3a3870");
    expect(Object.keys(t)).not.toContain("junk");
  });

  it("omits a slot whose token is not defined", () => {
    expect(readTheme(null, tokens({}))).toEqual({});
  });
});
