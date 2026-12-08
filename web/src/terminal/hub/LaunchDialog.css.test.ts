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

describe("launch field icon (PHUIHUB fix)", () => {
  it("the absolute icon rule targets its own class, never the confirm view's .kb-launch__lead paragraphs", () => {
    expect(css).not.toMatch(/#kb-launch-sheet\s+\.kb-launch__lead\s*\{/);
    const m = /#kb-launch-sheet \.kb-launch__fieldicon\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(m).toMatch(/position:\s*absolute/);
  });
});
