// DK-HUB - the desktop hub rules pinned as source (jsdom has no layout; the measured pins live in
// tests/e2e/spa-desktop-layout-probe.spec.ts and spa-terminals-hub.spec.ts). Node environment on
// purpose, like phoneCss.test.ts.

import { describe, expect, it } from "vitest";
import { FULL_LEVEL } from "./columnLevels";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const desk = read("../../styles/desk/hub.css");
const hub = read("../../styles/terminalsHub.css");
const switcher = read("../../styles/hubSwitcher.css");
const phone = read("../../styles/terminalsHubPhone.css");
const switcherPopover = read("../switcher/switcher.css");
const menu = read("../../../../ui/src/menu.css");

/**
 * The body of the first rule whose selector is exactly `sel` in `scope`. What comes before it is the end of
 * another rule, selector or comment: a longer selector that only ends in `sel` is another rule.
 */
function rule(scope: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
  return new RegExp(`(?:^|[{},;/])\\s*${esc}\\s*\\{([^}]*)\\}`).exec(scope)?.[1] ?? "";
}

describe("desk/hub.css (DK-HUB)", () => {
  it("lives in the desktop media query and never edits the shared rules", () => {
    expect(desk).toContain("@media (min-width: 861px)");
    expect(desk).not.toContain("max-width: 860px");
    expect(phone).toContain("@media (max-width: 860px)");
  });

  it("every selector is a :root:root one (the cascade convention)", () => {
    const bare = [...desk.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{/g)]
      .map((m) => m[1].trim())
      .filter((sel) => !sel.startsWith("@media"))
      .filter((sel) => !sel.split(",").every((part) => part.trim().startsWith(":root:root")));
    expect(bare).toEqual([]);
  });

  it("Clear completed sits under the groups, at the right end of the tools row, never over a group", () => {
    expect(desk).not.toContain("kb-hub__ended-wrap");
    expect(hub).not.toContain("kb-hub__ended-wrap");
    expect(rule(hub, ".kb-hub__tools > .kb-hub__clear")).toMatch(/margin-left:\s*auto/);
  });

  it("the Clear completed button keeps a 44 px target on a coarse pointer", () => {
    const at = desk.indexOf("(pointer: coarse)");
    expect(at).toBeGreaterThan(-1);
    expect(rule(desk.slice(at), ":root:root .kb-hub__clear")).toMatch(/min-height:\s*44px/);
  });

  it("DK-HUB-2: the page is 72rem wide below 1600 and grows to 112rem from there", () => {
    const at = desk.indexOf("@media (min-width: 1600px)");
    expect(at).toBeGreaterThan(-1);
    expect(rule(desk.slice(0, at), ":root:root .kb-hub")).toMatch(/max-width:\s*72rem/);
    expect(rule(desk.slice(at), ":root:root .kb-hub")).toMatch(/max-width:\s*112rem/);
  });

  it("from 1600 the PROJECTS are two columns that keep their own height; rows are always one per line", () => {
    const at = desk.indexOf("@media (min-width: 1600px)");
    const groups = rule(desk.slice(at), ":root:root .kb-hub__groups");
    expect(groups).toMatch(/display:\s*grid/);
    expect(groups).toMatch(/grid-template-columns:\s*repeat\(2,\s*minmax\(0,\s*1fr\)\)/);
    expect(groups).toMatch(/align-items:\s*start/);
    // No sheet lays the rows of a project out in columns: the list stays the base one-column flex.
    expect(desk).not.toContain(".kb-hub__list");
    const list = rule(hub, ".kb-hub__list");
    expect(list).toMatch(/display:\s*flex/);
    expect(list).toMatch(/flex-direction:\s*column/);
    // The row link takes the width its actions leave.
    expect(rule(hub, ".kb-hub__item > .kb-hub__row")).toMatch(/flex:\s*1 1 auto/);
  });

  it("does not hide the actions behind hover and never mentions them", () => {
    expect(desk).not.toMatch(/opacity:\s*0\b/);
    expect(desk).not.toContain("kb-hubact");
  });
});

describe("hubSearch.css (SEARCH)", () => {
  const find = read("./hubSearch.css");

  it("tokens only", () => {
    const bare = find.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(bare).not.toMatch(/#[0-9a-fA-F]{3,8}\b|\brgba?\(|z-index/);
    for (const m of bare.matchAll(/font-size:\s*([^;]+);/g)) expect(m[1]).toMatch(/^var\(--fs-/);
    expect(bare).not.toContain("--ink-dim");
  });

  it("the field, its button and every hit are 44 px on touch, and the field does not make iOS zoom", () => {
    const touch = find.slice(find.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(touch).toMatch(/\.kb-hubfind__input,\s*\.kb-hubfind__go,\s*\.kb-hubfind__hit\s*\{\s*min-height:\s*var\(--touch-min\)/);
    expect(touch).toMatch(/\.kb-hubfind__input\s*\{\s*font-size:\s*var\(--fs-input\)/);
  });

  it("a past conversation's title and its way on are 44 px on touch, and neither is cut or over the other", () => {
    const touch = find.slice(find.indexOf("@media (pointer: coarse), (max-width: 860px)"));
    expect(touch).toMatch(/\.kb-hubfind__door,\s*\.kb-hubfind__act\s*\{\s*min-height:\s*var\(--touch-min\)/);
    expect(rule(find, ".kb-hubfind__past")).toMatch(/flex-wrap:\s*wrap/);
    for (const sel of [".kb-hubfind__door", ".kb-hubfind__act"]) {
      expect(rule(find, sel), sel).toMatch(/overflow-wrap:\s*anywhere/);
      expect(rule(find, sel), sel).not.toMatch(/ellipsis|position/);
    }
  });

  it("the match is marked with the accent pair that is measured in every theme", () => {
    const mark = rule(find, ".kb-hubfind__mark");
    expect(mark).toMatch(/background:\s*var\(--accent-fill\)/);
    expect(mark).toMatch(/[^-]color:\s*var\(--accent-fill-fg\)/);
  });

  it("a hit shows its whole line: the match can stand anywhere in it", () => {
    const line = rule(find, ".kb-hubfind__line");
    expect(line).toMatch(/overflow-wrap:\s*anywhere/);
    expect(line).not.toContain("ellipsis");
  });
});

describe("terminalsHub.css groups and rows (TERMUI)", () => {
  it("a project is a bordered card on the panel surface", () => {
    const card = rule(hub, ".kb-hub__group");
    expect(card).toMatch(/border:\s*1px solid var\(--rule\)/);
    expect(card).toMatch(/border-radius:\s*var\(--radius-md\)/);
    expect(card).toMatch(/background:\s*var\(--bg-panel\)/);
  });

  it("a row's left edge repeats its state: working in --ok, needs in --warn; a completed row is muted", () => {
    expect(rule(hub, ".kb-hub__row")).toMatch(/border-left:\s*3px solid/);
    expect(rule(hub, '.kb-hub__row[data-run="working"]')).toMatch(/border-left-color:\s*var\(--ok\)/);
    expect(rule(hub, '.kb-hub__row[data-run="needs"]')).toMatch(/border-left-color:\s*var\(--warn\)/);
    expect(rule(hub, '.kb-hub__row[data-run="ended"]')).toMatch(/color:\s*var\(--ink-mute\)/);
  });

  it("the headline and the facts stay on one line each", () => {
    const headline = rule(hub, ".kb-hub__headline");
    expect(headline).toMatch(/text-overflow:\s*ellipsis/);
    expect(headline).toMatch(/white-space:\s*nowrap/);
    expect(rule(hub, ".kb-hub__facts")).toMatch(/white-space:\s*nowrap/);
  });

  it("the name of a copy is cut before it pushes the other facts out", () => {
    expect(hub).toMatch(/\.kb-hub__fact\[data-fact="copy"\],\s*\.kb-hub__fact\[data-fact="model"\],/);
  });

  it("the model and the branch each grow up to their own width: a short one stays whole, two long ones share", () => {
    const shared = /\.kb-hub__fact\[data-fact="model"\],\s*\.kb-hub__fact\[data-fact="branch"\]\s*\{([^}]*)\}/.exec(hub)?.[1] ?? "";
    expect(shared).toMatch(/flex:\s*1 1 0;/);
    expect(shared).toMatch(/max-width:\s*max-content/);
    expect(rule(hub, ".kb-hub__fact-clip")).toMatch(/text-overflow:\s*ellipsis/);
  });

  it("right-to-left text starts beside its state, in the hub's rows and in the list's", () => {
    expect(rule(hub, ".kb-hub__headline")).toMatch(/text-align:\s*left/);
    expect(rule(switcher, ".kb-hubsw__row")).toMatch(/text-align:\s*left/);
  });

  it("text that is read never takes the quiet token: the headline is full ink, nothing uses --ink-dim", () => {
    expect(rule(hub, ".kb-hub__headline")).toMatch(/color:\s*var\(--ink\)/);
    expect(rule(hub, ".kb-hub__group-run")).toMatch(/color:\s*var\(--ink-mute\)/);
    for (const sheet of [hub, desk, phone]) expect(sheet).not.toContain("--ink-dim");
  });

  it("the project's folder and name are one box that shrinks without wrapping", () => {
    const title = rule(hub, ".kb-hub__group-title");
    expect(title).toMatch(/display:\s*flex/);
    expect(title).toMatch(/min-width:\s*0/);
    expect(title).not.toMatch(/flex-wrap/);
    expect(rule(hub, ".kb-hub__group-icon")).toMatch(/flex:\s*none/);
    const name = rule(hub, ".kb-hub__group-name");
    expect(name).toMatch(/text-overflow:\s*ellipsis/);
    expect(name).toMatch(/white-space:\s*nowrap/);
  });

  it("End and Remove share one minimum width, so a completed row's link is as wide as a running one's", () => {
    expect(rule(hub, ".kb-hub__end")).toMatch(/min-width:\s*6\.5em/);
    expect(rule(hub, ".kb-hub__actions")).toMatch(/flex:\s*none/);
  });

  it("the Completed summary takes the row links' focus outline, not the browser's", () => {
    expect(rule(hub, ".kb-hub__ended > summary:focus-visible")).toMatch(/outline:\s*1px solid var\(--accent\)/);
    expect(hub).toMatch(/\.kb-hub__row:focus-visible,\s*\.kb-hub__ended > summary:focus-visible\s*\{/);
  });

  it("the dot between two facts is for the eye only: its alternative text is empty, so the row's name skips it", () => {
    const dot = rule(hub, ".kb-hub__fact + .kb-hub__fact::before");
    expect(dot).toMatch(/content:\s*"\\00b7"\s*\/\s*""/);
    // A browser without alternative text for content still draws the dot.
    expect(dot).toMatch(/content:\s*"\\00b7";/);
  });

  it("tokens only: no hex or rgb literal, no literal font size", () => {
    const bare = hub.replace(/\/\*[\s\S]*?\*\//g, "");
    expect(bare).not.toMatch(/[:\s(,]#[0-9a-fA-F]{3,8}\b/);
    expect(bare).not.toMatch(/\b(?:rgba?|hsla?)\(/);
    expect(bare).not.toMatch(/font-size:\s*(?!\s|var\()/);
  });
});

describe("hubSwitcher.css (DK-HUB)", () => {
  it("has no rotated text: the handle is an icon", () => {
    expect(switcher).not.toContain("vertical-rl");
    expect(switcher).not.toContain("writing-mode");
  });

  it("the column is as wide as it is given, small without that, and nothing about its width slides", () => {
    expect(rule(switcher, ".kb-hubframe")).toMatch(/grid-template-columns:\s*var\(--hub-col-w, 84px\) minmax\(0, 1fr\)/);
    expect(switcher.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/transition|animation/);
  });

  it("what a row shows at a width is on the frame, for every step", () => {
    // The last step but one has no rule of its own: what the steps before it hide is there, what the last one adds is not.
    for (const n of [1, 2, 3, 4, FULL_LEVEL]) expect(switcher).toContain(`[data-level="${n}"`);
    expect(switcher).toMatch(/\.kb-hubframe:not\(\[data-level="6"\]\) \.kb-hubsw__more,\s*\.kb-hubframe\[data-level="6"\] \.kb-hubsw__less \{\s*display:\s*none/);
    expect(rule(switcher, ".kb-hubsw__item[data-folded]")).toMatch(/display:\s*none/);
  });

  it("a row's paddings and gaps on its first line are px: how dense the page is does not change what fits", () => {
    expect(rule(switcher, ".kb-hubsw__row")).toMatch(/padding:\s*4px 5px;/);
    expect(rule(switcher, ".kb-hubsw__first")).toMatch(/gap:\s*4px;/);
    expect(rule(switcher, ".kb-hubsw__scroll")).toMatch(/padding:\s*4px;/);
  });

  it("only the name, the project and what it is doing end in an ellipsis on a row that is not large", () => {
    for (const sel of [".kb-hubsw__name", ".kb-hubsw__project"]) expect(rule(switcher, sel), sel).toMatch(/ellipsis/);
    for (const sel of [".kb-hubsw__word", ".kb-hubsw__number", ".kb-hubsw__row .kb-hubsw__state.kb-runbadge"]) expect(rule(switcher, sel), sel).not.toMatch(/ellipsis/);
  });

  it("the edge has a 24 px grip for a finger", () => {
    const at = switcher.indexOf("@media (pointer: coarse)");
    expect(rule(switcher.slice(at), ".kb-hubframe__edge::before")).toMatch(/width:\s*24px/);
    expect(rule(switcher, ".kb-hubframe__edge")).toMatch(/touch-action:\s*none/);
  });

  it("an open row's Disconnect control is always drawn, and a whole touch target on a coarse pointer", () => {
    const base = rule(switcher, ".kb-hubsw__close");
    expect(base).toMatch(/width:\s*24px/);
    expect(base).not.toMatch(/opacity|visibility|display:\s*none/);
    const at = switcher.lastIndexOf("@media (pointer: coarse)");
    expect(at).toBeGreaterThan(-1);
    expect(rule(switcher.slice(at), ".kb-hubsw__close")).toMatch(/width:\s*var\(--touch-min\)/);
  });

  it("keeps the class names scrollpin.css selects", () => {
    for (const cls of [".kb-hubframe", ".kb-hubframe__side", ".kb-hubframe__main"]) {
      expect(switcher).toContain(cls);
    }
  });
});

describe("a row link's hover and the buttons' font", () => {
  it("every hovered row is tinted and none of its words is underlined (app.css underlines a hovered link)", () => {
    for (const [css, row] of [
      [hub, ".kb-hub__row"],
      [switcher, ".kb-hubsw__row"],
    ] as const) {
      const hover = rule(css, `${row}:hover`);
      expect(hover, row).toMatch(/text-decoration:\s*none/);
      expect(hover, row).toMatch(/background:\s*var\(--bg-card-hi\)/);
      // A completed row has its own ground, which would hide that tint: it has its own hover too.
      expect(rule(css, `${row}[data-run="ended"]:hover`), row).toMatch(/background:\s*var\(--bg-card\)/);
    }
  });

  it("buttons take the page's font on the terminals surfaces only, and any class still overrides it", () => {
    expect(rule(hub, ":where(.kb-hub) :is(button, input)")).toMatch(/font-family:\s*inherit/);
    expect(rule(switcher, ":where(.kb-hubframe) :is(button, input)")).toMatch(/font-family:\s*inherit/);
  });
});

describe("switcher popover surface (DK-HUB)", () => {
  it("shares Menu's border, radius and padding", () => {
    const m = rule(menu, ".kb-menu__surface");
    for (const decl of [/border:\s*1px solid var\(--rule\)/, /border-radius:\s*var\(--radius-lg\)/, /padding:\s*var\(--pad-1\)/]) {
      expect(m).toMatch(decl);
      expect(switcherPopover).toMatch(decl);
    }
  });
});

describe("ELSEWHERE: the line of questions and the Board link", () => {
  it("are 44 px on touch", () => {
    const touch = hub.slice(hub.indexOf(".kb-hub__board {"));
    expect(touch).toMatch(/@media \(pointer: coarse\), \(max-width: 860px\)\s*\{\s*\.kb-hub__asks > a,\s*\.kb-hub__board\s*\{[^}]*min-height:\s*var\(--touch-min\)/);
  });
});
