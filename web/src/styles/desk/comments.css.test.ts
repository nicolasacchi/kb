// POLISH-WEB - source-text pin for the desktop comments panel's resolved rows: they read in `--ink-mute` at
// full opacity (the base `.cp__row--resolved { opacity: 0.7 }` in app.css would stack a second fade on
// top of the already quiet token and push the text under the 4.5:1 floor). `--ink-mute` on the row's own
// background (`--bg`) is checked per theme by `ui/scripts/theme-lint.mjs` (every bundled theme: 0 fails, no
// warning on `--bg`); this file keeps the row from drifting off that pair.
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
