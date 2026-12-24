import { describe, expect, it } from "vitest";
import { convThemeVars } from "./convTheme";

describe("convThemeVars", () => {
  it("maps the terminal theme to the view's custom properties", () => {
    const vars = convThemeVars({
      background: "#101010",
      foreground: "#eeeeee",
      cursor: "#8a7fff",
      selectionBackground: "#3a3870",
      red: "#cc3333",
      brightWhite: "#ffffff",
    });
    expect(vars["--kbcv-bg"]).toBe("#101010");
    expect(vars["--kbcv-fg"]).toBe("#eeeeee");
    expect(vars["--kbcv-accent"]).toBe("#8a7fff");
    expect(vars["--kbcv-sel"]).toBe("#3a3870");
    expect(vars["--kbcv-ansi-1"]).toBe("#cc3333");
    expect(vars["--kbcv-ansi-15"]).toBe("#ffffff");
    expect(vars["--kbcv-ansi-2"]).toBeUndefined();
  });

  it("a pale ink gets a larger share of itself in secondary text and less accent under a prompt", () => {
    const vars = convThemeVars({ background: "#fdf6e3", foreground: "#657b83", cursor: "#268bd2" });
    // The ink itself is under 4.5:1 here: secondary text cannot be more than the ink, and the band stays.
    expect(vars["--kbcv-dim-mix"]).toBe("100%");
    expect(vars["--kbcv-band-mix"]).toBeUndefined();
    const grey = convThemeVars({ background: "#ffffff", foreground: "#666666", cursor: "#0000ff" });
    expect(Number.parseInt(grey["--kbcv-dim-mix"], 10)).toBeGreaterThan(72);
    expect(Number.parseInt(grey["--kbcv-band-mix"], 10)).toBeLessThan(13);
  });

  it("a terminal colour that does not read on a tint gets a stronger tone; one that does keeps its own", () => {
    const vars = convThemeVars({ background: "#ffffff", foreground: "#111111", red: "#d93025", blue: "#00308f" });
    expect(vars["--kbcv-ansi-1"]).toBe("#d93025");
    expect(vars["--kbcv-tone-1"]).toMatch(/^#[0-9a-f]{6}$/i);
    expect(vars["--kbcv-tone-4"]).toBeUndefined();
  });

  it("a colour that is no colour changes no share", () => {
    expect(convThemeVars({ background: "transparent", foreground: "#111111" })["--kbcv-dim-mix"]).toBeUndefined();
  });

  it("an empty theme sets nothing (the stylesheet defaults stand)", () => {
    expect(convThemeVars({})).toEqual({});
  });
});
