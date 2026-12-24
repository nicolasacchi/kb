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

  it("PHUIHUB: the row is ONE 52 px card; the link and the 44 px More cell are siblings with a 1 px divider", () => {
    const card = rule(phone, ".kb-hub__item--phone");
    expect(card).toMatch(/min-height:\s*52px/);
    expect(card).toMatch(/border-radius:\s*var\(--radius-md\)/);
    // The link is its own box inside the card, never under the More cell.
    expect(rule(phone, ".kb-hub__item--phone > .kb-hub__row")).toMatch(/border:\s*0/);
    const slot = rule(phone, ".kb-hub__item--phone > .kb-hub__actions");
    expect(slot).toMatch(/border-left:\s*1px solid var\(--rule\)/);
    expect(slot).toMatch(/margin:[^;]*var\(--pad-1\)/);
    expect(rule(phone, ".kb-hub__item--phone .kb-hubact__btn")).toMatch(/width:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub__item--phone .kb-hubact__btn")).toMatch(/height:\s*var\(--touch-min\)/);
    // The sheet items are 48 px, and 44 px floors stay in the coarse rule.
    const actions = read("./hubActions.css");
    expect(rule(actions, ".kb-hubsheet__item")).toMatch(/min-height:\s*48px/);
    const coarse = actions.slice(actions.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(rule(coarse, ".kb-hubact__btn")).toMatch(/min-height:\s*44px/);
  });

  it("PHUIHUB: the header is 44 px with a title at the ramp's xl step and 44 px icon buttons; blocks sit 8 px apart", () => {
    expect(rule(phone, ".kb-hub__head--phone")).toMatch(/height:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub__head--phone .kb-hub__title")).toMatch(/font-size:\s*var\(--fs-xl\)/);
    expect(rule(phone, ".kb-hub__iconbtn")).toMatch(/width:\s*var\(--touch-min\)/);
    expect(rule(phone, ".kb-hub")).toMatch(/gap:\s*var\(--pad-2\)/);
  });

  it("the row link keeps the width: tight row gutters, and the sheet never exceeds the screen", () => {
    expect(rule(phone, ".kb-hub__item--phone > .kb-hub__row")).toMatch(/gap:\s*0\s+var\(--pad-1\)/);
    const actions = read("./hubActions.css");
    expect(rule(actions, ".kb-hubact__menu")).toMatch(/max-width:\s*calc\(100vw - 2 \* var\(--pad-3\)\)/);
    expect(rule(actions, "#kb-hub-row-sheet.kb-sheet")).toMatch(/max-height:\s*min\(70vh, 70dvh\)/);
  });

  it("the desktop Ended summary keeps its native disclosure triangle (no flex, no list-style none)", () => {
    const hub = read("../../styles/terminalsHub.css");
    const r = rule(hub, ".kb-hub__ended > summary");
    expect(r).not.toMatch(/display:\s*flex/);
    expect(r).not.toMatch(/list-style/);
  });

  it("PHUIHUB: Completed draws a rotating chevron (no CSS triangle) and Clear completed keeps a 44 px target in the tools row", () => {
    const actions = read("./hubActions.css");
    const block = actions.slice(actions.indexOf("@media (max-width: 860px)"));
    expect(rule(block, ".kb-hub__ended > summary")).toMatch(/display:\s*flex/);
    expect(block).not.toMatch(/summary::before/);
    expect(rule(block, ".kb-hub__ended[open] .kb-hub__chev")).toMatch(/rotate\(90deg\)/);
    // The button sits in the page's tools row now (a Trash and its words, no longer an icon-only
    // square beside the summary): its touch target is the rule on the button itself.
    const touch = actions.slice(actions.indexOf("@media (pointer: coarse), (max-width: 860px)", actions.indexOf(".kb-hub__note")));
    expect(rule(touch, ".kb-hub__clear")).toMatch(/min-height:\s*44px/);
    expect(rule(touch, ".kb-hub__ended > summary")).toMatch(/min-height:\s*44px/);
  });

  it("PHUIHUB: the filter strip is one 44 px line that scrolls sideways, chips are 44 px cells with a 32 px pill", () => {
    const strip = rule(phone, ".kb-hub__filters");
    expect(strip).toMatch(/flex-wrap:\s*nowrap/);
    expect(strip).toMatch(/overflow-x:\s*auto/);
    expect(strip).toMatch(/height:\s*var\(--touch-min\)/);
    expect(strip).toMatch(/mask-image:\s*linear-gradient\(to right/);
    const chip = rule(phone, ".kb-hub__chip");
    expect(chip).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(chip).toMatch(/border:\s*6px solid transparent/);
    expect(chip).toMatch(/white-space:\s*nowrap/);
    expect(chip).toMatch(/flex:\s*none/);
  });

  it("PHUIHUB: New session is a 56 px floating button above the tab bar; the page pads for it (at least 88 px)", () => {
    const fab = rule(phone, ".kb-hub__fab");
    expect(fab).toMatch(/position:\s*fixed/);
    expect(fab).toMatch(/right:\s*var\(--pad-3\)/);
    expect(fab).toMatch(/height:\s*56px/);
    expect(fab).toMatch(/env\(safe-area-inset-bottom/);
    // Sits ABOVE the fixed bottom tab bar, never over it.
    expect(fab).toMatch(/bottom:\s*calc\(var\(--tabbar-h\)/);
    // 56 button + 2 x 16 gaps = 88, plus the tab bar and the inset.
    expect(rule(phone, ".kb-hub")).toMatch(/padding:[^;]*calc\(var\(--tabbar-h\) \+ 56px \+ var\(--pad-3\) \* 2 \+ env\(safe-area-inset-bottom/);
    expect(rule(phone, ".kb-hub__fab[hidden]")).toMatch(/display:\s*none/);
    expect(css).toMatch(/prefers-reduced-motion:\s*no-preference\)\s*\{\s*\.kb-hub__fab\s*\{[^}]*animation:\s*kb-hub-fab-in 120ms/);
  });

  it("TITLEHUB: the Upload entry is an in-flow 44 px header control, never a second fixed bar", () => {
    const entry = rule(phone, ".kb-hub__head .kb-sendfile-entry--icon");
    expect(entry).not.toMatch(/position:\s*fixed/);
    // Its hidden file input must not widen the page (WebKit): the entry contains and clips it.
    expect(entry).toMatch(/position:\s*relative/);
    expect(entry).toMatch(/overflow:\s*hidden/);
    const btn = rule(phone, ".kb-hub__head .kb-sendfile-entry--icon .kb-sendfile-entry__btn");
    expect(btn).toMatch(/min-height:\s*var\(--touch-min\)/);
    expect(btn).toMatch(/width:\s*var\(--touch-min\)/);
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
