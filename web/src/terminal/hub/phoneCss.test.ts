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

  it("rows and the action slot are 44 px targets; the Actions button and its menu items are 44 px too", () => {
    expect(rule(phone, ".kb-hub__row")).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub__actions")).toMatch(/min-height:\s*var\(--touch-min\)/);
    // The row's only button on a phone is the Actions button (Pin and End live in its menu).
    const actions = read("./hubActions.css");
    const coarse = actions.slice(actions.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(rule(coarse, ".kb-hubact__btn")).toMatch(/min-height:\s*44px/);
    expect(rule(coarse, ".kb-hubact__item")).toMatch(/min-height:\s*44px/);
  });

  it("the row link keeps the width: tight row gutters, and the menu never exceeds the screen", () => {
    expect(rule(phone, ".kb-hub__row")).toMatch(/gap:\s*var\(--pad-1\)\s+var\(--pad-2\)/);
    expect(rule(phone, ".kb-hub__row")).toMatch(/padding:\s*var\(--pad-2\)\s*;/);
    const actions = read("./hubActions.css");
    expect(rule(actions, ".kb-hubact__menu")).toMatch(/max-width:\s*calc\(100vw - 2 \* var\(--pad-3\)\)/);
  });

  it("the desktop Ended summary keeps its native disclosure triangle (no flex, no list-style none)", () => {
    const hub = read("../../styles/terminalsHub.css");
    const r = rule(hub, ".kb-hub__ended > summary");
    expect(r).not.toMatch(/display:\s*flex/);
    expect(r).not.toMatch(/list-style/);
  });

  it("Clear ended is a quiet, borderless text button on the right of the summary row, as its sibling", () => {
    const actions = read("./hubActions.css");
    const block = actions.slice(actions.indexOf("@media (max-width: 860px)"));
    expect(rule(block, ".kb-hub__ended > summary")).toMatch(/display:\s*flex/);
    const clear = rule(block, ".kb-hub__ended-wrap > .kb-hub__clear");
    expect(clear).toMatch(/border:\s*0/);
    expect(clear).toMatch(/background:\s*transparent/);
    expect(clear).toMatch(/margin-left:\s*auto/);
    // The 44 px target stays from the coarse/phone rule.
    const coarse = actions.slice(actions.lastIndexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(rule(coarse, ".kb-hub__clear")).toMatch(/min-height:\s*44px/);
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

  it("TITLEHUB: the compact Upload entry is an in-flow 44 px header control, never a second fixed bar", () => {
    const entry = rule(phone, ".kb-hub__head .kb-sendfile-entry--compact");
    expect(entry).not.toMatch(/position:\s*fixed/);
    const btn = rule(phone, ".kb-hub__head .kb-sendfile-entry--compact .kb-sendfile-entry__btn");
    expect(btn).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(css).not.toMatch(/kb-sendfile-entry[^{]*\{[^}]*position:\s*fixed/);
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
