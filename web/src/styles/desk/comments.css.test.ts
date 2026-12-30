// POLISH-WEB - source-text pin for the desktop comments panel's resolved rows: they read in `--ink-mute` at
// full opacity (the base `.cp__row--resolved { opacity: 0.7 }` in app.css would stack a second fade on
// top of the already quiet token and push the text under the 4.5:1 floor). `--ink-mute` on the row's own
// background (`--bg-card`) is checked per theme by `ui/scripts/theme-lint.mjs` (every bundled theme); this file keeps the row from drifting off that pair.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const css = fs
  .readFileSync(new URL("./comments.css", import.meta.url), "utf8")
  .replace(/\/\*[\s\S]*?\*\//g, "");

const block = (selector: string): string => {
  const i = css.indexOf(`${selector} {`);
  expect(i, `rule for ${selector}`).toBeGreaterThanOrEqual(0);
  return css.slice(i, css.indexOf("}", i));
};

// The panel beside the document gives the ground, the frame and the typeface; a tab that sets its own looks
// like a panel inside a panel.
describe("Comments and Versions inside the panel", () => {
  const read = (name: string) =>
    fs.readFileSync(new URL(name, import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

  it("fill its body, with no frame, ground or fixed width of their own", () => {
    const rule = read("../app.css").match(/\.comments-panel,\s*\.versions-panel\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(rule).toContain("width: 100%");
    expect(rule).toContain("min-height: 0");
    expect(rule).not.toMatch(/border|background|font-family/);
    expect(read("../versions.css")).not.toMatch(/\.versions-panel|\.vp__title/);
  });

  it("leave the filter that is on its tint: the wide-window rule sets no ground", () => {
    expect(read("../app.css")).toMatch(/\.cp__filter-btn\.is-active\s*\{[^}]*background: var\(--accent-bg\)/);
    // It outweighs the rule above, so a ground here would hide which filter is on.
    expect(block(":root:root .comments-panel .cp__filter-btn")).not.toContain("background");
  });

  it("never set a label in capitals", () => {
    const own = [...`${read("../app.css")}${read("../versions.css")}`.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter(([, sel]) =>
      /\.(?:cp|vp)__/.test(sel!),
    );
    expect(own.length).toBeGreaterThan(80);
    expect(own.filter(([, , body]) => /text-transform/.test(body!)).map(([, sel]) => sel!.trim())).toEqual([]);
  });
});

describe("desk/comments.css resolved rows", () => {
  it("keeps a resolved row at full opacity", () => {
    expect(block(":root:root .comments-panel .cp__row--resolved")).toMatch(/opacity:\s*1\b/);
  });

  it("colours resolved body and reply text with --ink-mute only", () => {
    const b = block(
      ":root:root .comments-panel .cp__row--resolved .cp__row-body,\n  :root:root .comments-panel .cp__row--resolved .cp__reply",
    );
    expect(b).toMatch(/color:\s*var\(--ink-mute\)/);
    expect(b).not.toMatch(/opacity/);
  });

  it("colours the resolved caption with --ink-mute", () => {
    expect(block(":root:root .comments-panel .cp__row-resolved")).toMatch(/color:\s*var\(--ink-mute\)/);
  });
});
