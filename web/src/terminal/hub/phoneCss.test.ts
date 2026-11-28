// HUBPHONE - the hub's phone rules, pinned as source (jsdom has no layout; the
// measured pins live in tests/e2e/spa-terminals-hub-phone.spec.ts). Node
// environment on purpose, like LaunchDialog.css.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("../../styles/terminalsHubPhone.css");

/** The body of the first rule whose selector list contains `sel`, searched in `scope`. */
function rule(scope: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
  return new RegExp(`(?:^|[},\\s])${esc}\\s*(?:,[^{]*)?\\{([^}]*)\\}`).exec(scope)?.[1] ?? "";
}
const phoneStart = css.indexOf("@media (max-width: 860px)");
// The phone block runs to its closing brace at column zero.
const phone = css.slice(phoneStart, css.indexOf("\n}\n", phoneStart));
const outside = css.slice(css.indexOf("\n}\n", phoneStart));

describe("hub phone rules (HUBPHONE)", () => {
  it("lives in the <=860px block", () => {
    expect(phoneStart).toBeGreaterThan(-1);
    expect(phone.length).toBeGreaterThan(200);
  });

  it("rows, the action slot and End are 44 px targets", () => {
    expect(rule(phone, ".kb-hub__row")).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub__actions")).toMatch(/min-height:\s*var\(--touch-min\)/);
    const end = rule(phone, ".kb-hub__end");
    expect(end).toMatch(/min-width:\s*var\(--touch-min\)/);
    expect(end).toMatch(/min-height:\s*var\(--touch-min\)/);
  });

  it("the filter strip is one line that scrolls sideways, chips are 44 px", () => {
    const strip = rule(phone, ".kb-hub__filters");
    expect(strip).toMatch(/flex-wrap:\s*nowrap/);
    expect(strip).toMatch(/overflow-x:\s*auto/);
    const chip = rule(phone, ".kb-hub__chip");
    expect(chip).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(chip).toMatch(/white-space:\s*nowrap/);
    expect(chip).toMatch(/flex:\s*none/);
  });

  it("New session is a fixed bottom bar with the safe-area inset, and the page pads for it", () => {
    const bar = rule(phone, ".kb-hub__new");
    expect(bar).toMatch(/position:\s*fixed/);
    expect(bar).toMatch(/env\(safe-area-inset-bottom/);
    // Sits ABOVE the fixed bottom tab bar, never over it.
    expect(bar).toMatch(/bottom:\s*calc\(var\(--tabbar-h\)/);
    expect(rule(phone, ".kb-hub")).toMatch(/padding-bottom:\s*calc\(var\(--tabbar-h\)/);
    expect(bar).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub")).toMatch(/padding-bottom:\s*calc\([^;]*--touch-min[^;]*safe-area-inset-bottom/);
  });

  it("the launch sheet footer is sticky, opaque and clears the home indicator", () => {
    const foot = rule(outside, "#kb-launch-sheet .kb-launch__actions");
    expect(foot).toMatch(/position:\s*sticky/);
    expect(foot).toMatch(/bottom:\s*0/);
    expect(foot).toMatch(/env\(safe-area-inset-bottom/);
    expect(foot).toMatch(/background:\s*var\(--bg-panel\)/);
  });

  it("tokens only: no hex or rgb literal", () => {
    const bare = css.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(bare).not.toMatch(/[:\s(,]#[0-9a-fA-F]{3,8}\b/);
    expect(bare).not.toMatch(/\brgba?\(/);
  });

  it("the status pill steps aside while the launch sheet is open", () => {
    expect(css).toMatch(/:root:has\(#kb-launch-sheet\)\s+\.pill-container\s*\{\s*display:\s*none/);
  });
});
