// DISP14 - source-text checks on the board's stylesheet: every touch target is
// the 44 px token, and the sheet carries no literal the ratchet counts.
import { describe, expect, it } from "vitest";

// Node's fs via `process.getBuiltinModule` typed as `any` (web/ has no Node typings;
// same trick as styles/tokens.palette.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const css = fs.readFileSync(new URL("../../styles/dispatch.css", import.meta.url), "utf8");
const code = css.replace(/\/\*[\s\S]*?\*\//g, "");

describe("dispatch.css", () => {
  it("sizes every button and the sessions-head link to the touch token", () => {
    expect(code).toMatch(/\.kb-dispatch__btn\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-dispatch-link\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
  });

  it("goes to one column under the phone breakpoint", () => {
    expect(code).toMatch(/@media \(max-width: 860px\)[\s\S]*\.kb-dispatch__btns\s*\{[^}]*flex-direction:\s*column/);
  });

  it("uses tokens only: no hex colour, no px font size, no z-index", () => {
    expect(code).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(code).not.toMatch(/font-size:\s*[0-9.]+(px|rem)/);
    expect(code).not.toMatch(/z-index/);
  });

  it("DISP31: the pending chip and the consent buttons are the touch size on a phone", () => {
    const phone = fs
      .readFileSync(new URL("../../styles/phone/consent.css", import.meta.url), "utf8")
      .replace(/\/\*[\s\S]*?\*\//g, "");
    expect(phone).toMatch(/:root:root \.kb-dispatch-link--pending\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(phone).toMatch(/:root:root \.kb-dispatch__need \.kb-dispatch__btn\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(phone).toMatch(/\.kb-dispatch__edit-text\s*\{[^}]*font-size:\s*var\(--fs-input\)/);
    // The base chip rule also meets the token (it inherits the link's).
    expect(code).toMatch(/\.kb-dispatch-link--pending\s*\{/);
  });

  it("DISPRULEUI: an enabled quiet button reads as interactive and a disabled one reads differently", () => {
    const quiet = code.match(/\.kb-dispatch__btn--quiet\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(quiet).toMatch(/border-color:\s*var\(--accent\)/);
    expect(quiet).toMatch(/color:\s*var\(--ink\)/);
    expect(quiet).not.toMatch(/(^|[;\s])color:\s*var\(--ink-mute\)/);
    const off = code.match(/\.kb-dispatch__btn--quiet:disabled[^{]*\{([^}]*)\}/)?.[1] ?? "";
    expect(off).toMatch(/border-style:\s*dashed/);
    expect(off).toMatch(/var\(--ink-mute\)/);
    expect(code).toMatch(/\.kb-dispatch__btn--quiet:focus-visible\s*\{[^}]*outline/);
  });

  it("DISPRULEUI: the rule form clears the phone tab bar when scrolled into view", () => {
    expect(code).toMatch(/\.kb-dispatch__rule-form\s*\{[^}]*scroll-margin-bottom:[^;]*var\(--tabbar-h\)/);
  });
});
