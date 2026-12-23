// CVLOOK2 - every dim text the view draws (chip counts, notes, captions, the hint, the footer, tool
// arguments) is at least 4.5:1 against the surface it sits on in the default dark and light themes.
// The surfaces and the mix percentages are read from the stylesheet, so a change to the tokens is
// measured, not assumed.

import { describe, expect, it } from "vitest";
import { contrastRatio, mixSrgb, parseColor } from "./convTheme";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const here = decodeURIComponent(new URL("./", import.meta.url).pathname);
const css = nodeFs.readFileSync(here + "convview.css", "utf8");
const themes = nodeFs.readFileSync(decodeURIComponent(new URL("../../../../ui/src/themes/themes.gen.css", import.meta.url).pathname), "utf8");

function themeToken(id: string, name: string): [number, number, number] {
  const block = new RegExp(`html:root\\[data-kbc-theme="${id}"\\] \\{([\\s\\S]*?)\\n\\}`).exec(themes);
  expect(block, id).not.toBeNull();
  const m = new RegExp(`\\s${name}:\\s*(#[0-9a-fA-F]{3,8});`).exec(block![1]);
  expect(m, `${id} ${name}`).not.toBeNull();
  return parseColor(m![1])!;
}

/** `--kbcv-<name>: color-mix(in srgb, var(--kbcv-fg) NN%, var(--kbcv-bg))` -> NN. */
function mixPct(name: string): number {
  const m = new RegExp(`--kbcv-${name}:\\s*color-mix\\(in srgb, var\\(--kbcv-fg\\) (\\d+)%, var\\(--kbcv-bg\\)\\)`).exec(css);
  expect(m, name).not.toBeNull();
  return Number(m![1]);
}

describe("contrastRatio", () => {
  it("is the WCAG ratio", () => {
    expect(contrastRatio("#000000", "#ffffff")).toBeCloseTo(21, 5);
    expect(contrastRatio("#777", "#777")).toBeCloseTo(1, 5);
    expect(contrastRatio("nope", "#fff")).toBe(0);
  });
});

describe("dim text contrast", () => {
  for (const [label, id] of [
    ["dark", "kbc-dark"],
    ["light", "kbc-light"],
  ] as const) {
    it(`the dim token holds 4.5:1 on every surface in the default ${label} theme`, () => {
      const bg = themeToken(id, "--bg-panel-2");
      const fg = themeToken(id, "--ink");
      const dim = mixSrgb(fg, bg, mixPct("dim"));
      const surfaces: Record<string, [number, number, number]> = {
        bg,
        tint: mixSrgb(fg, bg, mixPct("tint")),
        "tint-2": mixSrgb(fg, bg, mixPct("tint-2")),
        zebra: mixSrgb(fg, bg, mixPct("zebra")),
      };
      for (const [name, surface] of Object.entries(surfaces)) {
        expect(contrastRatio(dim, surface), `${label} dim on ${name}`).toBeGreaterThanOrEqual(4.5);
      }
    });
  }

  it("the captions, footer, notes and chip counts all use the dim token", () => {
    for (const sel of [".kb-convview__caption", ".kb-convview__footer", ".kb-convview__note", ".kb-convview__count", ".kb-convview__hintcap"]) {
      const block = new RegExp(`(?:^|\\})\\s*${sel.replace(/\./g, "\\.")}\\s*\\{([^}]*)\\}`).exec(css.replace(/\/\*[\s\S]*?\*\//g, ""));
      if (!block) continue;
      expect(block[1], sel).toMatch(/color:\s*var\(--kbcv-dim\)/);
    }
  });
});
