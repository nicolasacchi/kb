import { describe, expect, it } from "vitest";
import { convThemeVars, readTermFontPx } from "./convTheme";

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

  it("an empty theme sets nothing (the stylesheet defaults stand)", () => {
    expect(convThemeVars({})).toEqual({});
  });
});

describe("readTermFontPx", () => {
  it("is null with no root", () => {
    expect(readTermFontPx(null)).toBeNull();
  });
});
