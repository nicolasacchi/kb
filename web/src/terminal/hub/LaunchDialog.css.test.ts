// HUBHOST — the phone launch sheet's height rule, pinned as source (jsdom has
// no layout). Node environment on purpose: it reads the CSS file from disk the
// way terminalCss.test.ts does.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("./LaunchDialog.css");

describe("phone Sheet height (HUBHOST)", () => {
  it("the launch sheet is clamped in dynamic viewport units, not static vh", () => {
    const rule = /#kb-launch-sheet\.kb-sheet\s*\{[^}]*\}/.exec(css)?.[0] ?? "";
    expect(rule).toMatch(/height:\s*min\(var\(--sheet-h, 92dvh\), 92dvh\)/);
    expect(rule).toMatch(/max-height:\s*100dvh/);
  });
});

describe("phone launch sheet rules (PHUIHUB)", () => {
  const rule = (sel: string): string => {
    const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
    return new RegExp(`(?:^|[},\\s])${esc}\\s*\\{([^}]*)\\}`).exec(css)?.[1] ?? "";
  };
  it("the header X is a 44 x 44 control, scoped to the sheet", () => {
    const x = rule("#kb-launch-sheet .kb-launch__x");
    expect(x).toMatch(/width:\s*var\(--touch-min\)/);
    expect(x).toMatch(/height:\s*var\(--touch-min\)/);
    // The desktop dialog's own X rule is untouched.
    expect(rule(".kb-launch__x")).toMatch(/min-width:\s*32px/);
  });
  it("harness tiles are a two-column grid of 44 px tiles", () => {
    expect(rule("#kb-launch-sheet .kb-launch__chips")).toMatch(/grid-template-columns:\s*repeat\(2, minmax\(0, 1fr\)\)/);
    expect(rule("#kb-launch-sheet .kb-launch__chip")).toMatch(/min-height:\s*var\(--touch-min\)/);
  });
  it("the primary fills the footer and desktop dialog rules are not scoped to the sheet", () => {
    expect(rule("#kb-launch-sheet .kb-launch__btn--go")).toMatch(/flex:\s*1 1 auto/);
    expect(rule(".kb-launch__chips")).toMatch(/display:\s*flex/);
    expect(rule(".kb-launch__modal")).toMatch(/width:\s*min\(560px, 92vw\)/);
  });
});

describe("the first prompt grows with its text", () => {
  it("the field and the unseen copy that gives it its height share one box, one font and one cap", () => {
    const both = /\.kb-launch__grow > textarea,\s*\.kb-launch__grow::after\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    for (const p of ["grid-area", "padding", "border", "font-family", "font-size", "line-height", "max-height"]) {
      expect(both, p).toMatch(new RegExp(`(?:^|\\s)${p}:`));
    }
    // Neither side may set one of them again.
    for (const own of [/\n\.kb-launch__grow > textarea\s*\{([^}]*)\}\n\.kb-launch__grow::after/, /\}\n\.kb-launch__grow::after\s*\{([^}]*)\}/]) {
      const body = own.exec(css)?.[1] ?? "";
      expect(body).not.toBe("");
      expect(body).not.toMatch(/padding|border|font|line-height|max-height|white-space/);
    }
  });
});

describe("the phone sheet's button bar", () => {
  it("has no padding of the scroller or the form under it (a strip where the form would show)", () => {
    for (const sel of ["#kb-launch-sheet .kb-sheet__body", "#kb-launch-sheet .kb-launch"]) {
      const at = css.indexOf(`\n${sel} {`);
      expect(at, sel).toBeGreaterThan(-1);
      expect(css.slice(at, css.indexOf("}", at)), sel).toMatch(/padding-bottom:\s*0;/);
    }
  });
});

describe("the phone sheet with the soft keyboard up", () => {
  it("ends at the visual viewport's bottom edge and is never taller, and only then", () => {
    const at = css.indexOf(".kb-launch__layer[data-kb-keyboard] #kb-launch-sheet {");
    expect(at).toBeGreaterThan(-1);
    const up = css.slice(at, css.indexOf("}", at));
    expect(up).toMatch(/bottom:\s*max\(0px, calc\(100% - var\(--kb-term-vvh\) - var\(--kb-term-vvt\)\)\)/);
    expect(up).toMatch(/max-height:\s*var\(--kb-term-vvh\)/);
    // No other rule of the sheet reads the variables: without a keyboard nothing moves.
    expect((css.slice(0, at) + css.slice(at + up.length)).match(/var\(--kb-term-vv/g)).toBeNull();
  });
});

describe("forced colours", () => {
  it("the chosen tab and the chosen harness carry the system's selection colour", () => {
    const block = css.slice(css.indexOf("@media (forced-colors: active)"));
    expect(block).toMatch(/\.kb-launch__tab\s*\{\s*border-bottom-color:\s*Canvas;/);
    expect(block).toMatch(/\.kb-launch__tab\[aria-selected="true"\]\s*\{\s*border-bottom-color:\s*Highlight;/);
    const chip = /\.kb-launch__chip\[aria-checked="true"\]\s*\{([^}]*)\}/.exec(block)?.[1] ?? "";
    expect(chip).toMatch(/background:\s*Highlight;/);
    expect(chip).toMatch(/[^-]color:\s*HighlightText;/);
  });
});

describe("launch field icon (PHUIHUB fix)", () => {
  it("the absolute icon rule targets its own class, never the confirm view's .kb-launch__lead paragraphs", () => {
    expect(css).not.toMatch(/#kb-launch-sheet\s+\.kb-launch__lead\s*\{/);
    const m = /#kb-launch-sheet \.kb-launch__fieldicon\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(m).toMatch(/position:\s*absolute/);
  });
});
