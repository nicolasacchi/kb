// GSPA1 - source-text checks on the board's stylesheet: tokens only (no hex colour, no literal type size, no
// stacking literal: the ratchet counts them), every control the touch size, and one narrow-screen block that stacks.
import { describe, expect, it } from "vitest";

// Node's fs via `process.getBuiltinModule` typed as `any` (web/ has no Node typings).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const css = fs.readFileSync(new URL("../../styles/guests.css", import.meta.url), "utf8");
const code = css.replace(/\/\*[\s\S]*?\*\//g, "");

describe("guests.css", () => {
  it("uses tokens only: no hex colour, no px or rem type size, no stacking literal", () => {
    expect(code).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(code).not.toMatch(/font-size:\s*[0-9.]+(px|rem)/);
    expect(code).not.toMatch(/z-index/);
    expect(css).not.toMatch(/z-index/);
  });

  it("sizes every control to the touch token", () => {
    expect(code).toMatch(/\.kb-guests__btn\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-guests-link\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-guests__select\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-guests__field--check\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-guests__btn--icon\s*\{[^}]*min-width:\s*var\(--touch-min\)/);
    expect(code).toMatch(/\.kb-guests__back\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
  });

  it("stacks the four blocks in one column under the phone breakpoint", () => {
    expect(code).toMatch(/@media \(max-width: 860px\)[\s\S]*\.kb-guests__blocks\s*\{[^}]*grid-template-columns:\s*1fr/);
  });

  it("an enabled button and a disabled one never look alike", () => {
    const base = code.match(/\.kb-guests__btn\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(base).toMatch(/border:\s*1px solid var\(--accent\)/);
    const off = code.match(/\.kb-guests__btn:disabled\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(off).toMatch(/border-style:\s*dashed/);
    expect(off).toMatch(/var\(--ink-mute\)/);
  });
});
