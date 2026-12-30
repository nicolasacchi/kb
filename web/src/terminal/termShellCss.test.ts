// BA11Y — the rail's focus rings, pinned as source (jsdom has no layout or paint).
// Node environment on purpose, like vis2Css.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const css = read("./termShell.css");
/** The shared side panel, which the rail, the strip and the sheet are. */
const panelCss = read("../../../ui/src/sidepanel.css");
const touchCss = read("./phone/sheetTouch.css");

/** The body of the rule whose selector list ends with `sel`. */
function rule(sel: string, sheet = css): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
  return new RegExp(`(?:^|[},])\\s*${esc}\\s*\\{([^}]*)\\}`, "m").exec(sheet)?.[1] ?? "";
}

describe("tab count badges stay clear of the glyph", () => {
  for (const box of [".kb-panel__tab", ".kb-panel__mini-btn"]) {
    it(`on ${box} it is placed from the button's corner, not from the 14 px glyph's`, () => {
      expect([...panelCss.matchAll(/([^{}]+)\{([^}]*)\}/g)].filter((m) => (m[1] ?? "").trim() === box).map((m) => m[2]).join(";")).toMatch(/position:\s*relative/);
      const icon = rule(".kb-panel__tab-icon", panelCss);
      expect(icon).toMatch(/display:\s*inline-flex/);
      expect(icon).not.toMatch(/position:/);
      const b = rule(".kb-panel__badge", panelCss);
      expect(b).toMatch(/position:\s*absolute/);
      expect(b).toMatch(/top:\s*calc\(var\(--pad-1\) \* -1 - 1px\)/);
      expect(b).toMatch(/right:\s*calc\(var\(--pad-1\) \* -1 - 1px\)/);
      // 12 px of digits and the border: a taller line reaches down into the glyph.
      expect(b).toMatch(/line-height:\s*1;/);
    });
  }

  it("the strip's eight tabs touch, so there a count ends at its own tab's border, the open tab's too", () => {
    const b = rule(".kb-panel__tabs:has(> :nth-child(8)) .kb-panel__badge", panelCss);
    expect(b).toMatch(/position:\s*absolute/);
    expect(b).toMatch(/right:\s*-1px;/);
  });
});

describe("the tab bodies' scroller", () => {
  it("holds the absolute boxes of its content: outside it they would make the page scroll", () => {
    const panel = rule(".kb-panel__body", panelCss);
    expect(panel).toMatch(/overflow-y:\s*auto/);
    expect(panel).toMatch(/position:\s*relative/);
  });
});

describe("the closed panels grip is wide enough to touch", () => {
  it("its hit area reaches var(--touch-min) in from the edge, without widening the drawn grip", () => {
    expect(rule('.kb-termshell__sheet[data-open="0"] .kb-termshell__handle')).toMatch(/position:\s*relative/);
    const hit = rule('.kb-termshell__sheet[data-open="0"] .kb-termshell__handle::before');
    expect(hit).toMatch(/content:\s*""/);
    expect(hit).toMatch(/position:\s*absolute/);
    expect(hit).toMatch(/right:\s*0;/);
    expect(hit).toMatch(/width:\s*var\(--touch-min\);/);
    expect(read("../../../ui/src/tokens.css")).toMatch(/--touch-min:\s*44px;/);
    expect(rule('.kb-termshell__sheet[data-open="0"] .kb-termshell__handle')).toMatch(/min-width:\s*28px/);
    // The panel's box cuts what reaches out of it; the sheet does not.
    expect(rule(":where(.kb-panel)", panelCss)).toMatch(/overflow:\s*hidden/);
    expect(rule(".kb-termshell__sheet")).toMatch(/overflow:\s*visible/);
  });

  it("Jump to latest stands clear of it where the two share a height", () => {
    expect(css).toMatch(/body:has\(\.kb-termshell__sheet\[data-open="0"\]\) \.kb-term-phone__jump \{\s*right:\s*calc\(var\(--touch-min\) \+ var\(--pad-1\)\);/);
  });
});

describe("phone layers over the terminal", () => {
  /** The layers of `body:has(:is(...))` in front of `target`. */
  const layers = (sheet: string, target: string): string[] => {
    const at = sheet.indexOf(target);
    return (at < 0 ? undefined : /body:has\(:is\(([^)]*)\)\)\s*$/.exec(sheet.slice(0, at))?.[1])?.split(", ") ?? [];
  };
  const needs = read("./needs/needsYou.css");
  const LAND = "@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {";
  const KEYBOARD = ".kb-termshell__sheet[data-kb-keyboard]";

  it("the closed panels grip goes out of sight under every sheet, under Find and while the keyboard is up", () => {
    const grip = layers(css, ' .kb-termshell__sheet[data-open="0"] {\n  display: none;');
    // The strip and the grip lie over the same terminal: what hides the strip hides the grip.
    const strip = layers(needs, " .kb-needs--phone {\n  display: none;");
    expect(strip).toEqual([".kb-term-phone__conv", ".kb-term-more"]);
    expect(grip).toEqual([...strip, ".kb-term-phone__find", ".kb-drive__cmdsheet", ".kb-drive__long", "#kb-term-switcher-sheet", "#kb-confirm-sheet"]);
    expect(css).toMatch(/\.kb-termshell__sheet\[data-open="0"\]\[data-kb-keyboard\],\s*body:has/);
    // An open sheet is never taken away.
    expect(css).not.toMatch(/body:has[^{]*\.kb-termshell__sheet(?:\[data-open="1"\])?\s*\{/);
  });

  it("the needs-you strip gives way to what is typed into: to a sheet over a keyboard, and on a landscape phone to either", () => {
    expect(rule(`body:has(${KEYBOARD}):has(:is(.kb-drive__cmdsheet, .kb-drive__long)) .kb-needs--phone`, needs)).toMatch(/display:\s*none/);
    const land = needs.slice(needs.indexOf(LAND));
    expect(layers(land, " .kb-needs--phone {\n    display: none;")).toEqual([KEYBOARD, ".kb-drive__cmdsheet", ".kb-drive__long"]);
    // Opened out over a keyboard, the card is held to three rows.
    expect(rule(`.kb-termshell:has(> ${KEYBOARD}) .kb-termshell__needs`)).toMatch(/max-height:\s*calc\(var\(--touch-min\) \* 3\)/);
  });

  it("on a landscape phone the open panels sheet takes nearly the whole visual viewport", () => {
    const land = css.slice(css.indexOf(LAND));
    const inLand = (sel: string): string => land.slice(land.indexOf(`  ${sel} {`)).split("}", 1)[0] ?? "";
    expect(css).toContain(LAND);
    expect(inLand('.kb-termshell__sheet[data-open="1"]')).toMatch(/max-height:\s*calc\(100dvh - var\(--pad-3\)\);/);
    expect(inLand('.kb-termshell__sheet[data-open="1"][data-kb-keyboard]')).toMatch(/max-height:\s*var\(--kb-term-vvh, 100dvh\);/);
  });

  it("in every phone sheet the handle and the tabs keep their place, and only the tab body gives way and scrolls", () => {
    // Not in a media block: portrait and landscape alike.
    const body = /(?:^|\})\s*\.kb-termshell__sheet-body\s*\{([^}]*)\}/.exec(css.replace(/@media[^{]*\{(?:[^{}]*\{[^}]*\})*\s*\}/g, ""))?.[1] ?? "";
    expect(body).toMatch(/display:\s*flex/);
    expect(body).toMatch(/flex-direction:\s*column/);
    expect(body).toMatch(/min-height:\s*0/);
    // The handle is the sheet's Close.
    for (const sel of [".kb-panel__handle", ".kb-panel__tabs"]) expect(rule(sel, panelCss), sel).toMatch(/flex:\s*none/);
    const panel = rule(".kb-panel__body", panelCss);
    expect(panel).toMatch(/flex:\s*1 1 auto/);
    expect(panel).toMatch(/min-height:\s*0/);
    expect(rule(".kb-termshell__panel")).not.toMatch(/height|flex|overflow/);
  });

  it("below 480 px the open tab's name leaves the strip and stands in the handle row; from there on it is the other way round", () => {
    const phone = '.kb-termshell[data-kb-term-layout="phone"]';
    const at = touchCss.indexOf("@media (max-width: 479px) {");
    expect(at).toBeGreaterThan(0);
    const small = touchCss.slice(at, touchCss.indexOf("@media", at + 1));
    expect(rule(`${phone} .kb-panel__handle-name`, touchCss.slice(0, at))).toMatch(/display:\s*none/);
    expect(small).toMatch(/\.kb-panel__handle-name \{\s*display: block;/);
    // Not painted, but still the tab's accessible name.
    expect(small).toMatch(/\.kb-panel__tab-label \{[^}]*clip-path: inset\(50%\);/);
    expect(small).not.toMatch(/\.kb-panel__tab-label \{[^}]*display: none/);
    // Eight equal tabs there, a finger wide each while the phone has the room for it.
    const tab = `${phone} .kb-termshell__sheet-body > .kb-panel__tabs > .kb-panel__tab[role="tab"]`;
    expect(rule(tab, touchCss.slice(0, at))).toMatch(/min-width:\s*min\(var\(--touch-min\), 12\.5%\);/);
    expect(small).toMatch(/\.kb-panel__tab\[role="tab"\] \{\s*flex: 1 1 0;\s*padding-inline: 0;/);
  });

  it("the open panels sheet ends at the visual viewport's bottom and takes half of its height; with no keyboard that is 0 and 50dvh", () => {
    const open = rule('.kb-termshell__sheet[data-open="1"]');
    const portrait = rule('.kb-termshell[data-kb-term-layout="phone"] .kb-termshell__sheet[data-open="1"]', read("./phone/sheetTouch.css"));
    // A plain `bottom: 0` or `dvh` leaves the lower part behind an iOS keyboard.
    expect(open).toMatch(/bottom:\s*max\(0px, calc\(100% - var\(--kb-term-vvh, 100%\) - var\(--kb-term-vvt, 0px\)\)\);/);
    for (const r of [open, portrait]) expect(r).toMatch(/max-height:\s*calc\(var\(--kb-term-vvh, 100dvh\) \* 0\.5(?: \+ var\(--touch-min\) \/ 3)?\);/);
  });

  it("an empty needs slot is no box on a phone either: the phone rule sets no display of its own", () => {
    expect(rule(".kb-termshell__needs:empty")).toMatch(/display:\s*none/);
    expect(rule('.kb-termshell[data-kb-term-layout="phone"] .kb-termshell__needs')).not.toMatch(/display:/);
  });
});

describe("rail focus rings", () => {
  it("every rail control has a 2 px accent ring", () => {
    const RING = /outline:\s*2px solid var\(--accent\)/;
    expect(rule(".kb-termshell__toggle:focus-visible")).toMatch(RING);
    expect(rule("button.kb-panel__handle:focus-visible", panelCss)).toMatch(RING);
    for (const c of [".kb-panel__tabs > .kb-panel__tab", ".kb-panel__strip-end > button", ".kb-panel__body[tabindex]", "button.kb-panel__mini-btn"]) {
      expect(panelCss, c).toContain(`${c}:focus-visible,`);
    }
  });

  it("the selected tab's ring stands off its accent border instead of sitting on it", () => {
    // The selected tab is accent-bordered at rest: an inset accent ring on it is no visible change.
    const open = '.kb-panel__tabs > .kb-panel__tab[aria-selected="true"]';
    expect(rule(open, panelCss)).toMatch(/border-color:\s*var\(--accent\)/);
    const off = /outline-offset:\s*(-?\d+)px/.exec(rule(`${open}:focus-visible`, panelCss))?.[1];
    expect(off, "the selected tab's own outline-offset").toBeDefined();
    expect(Number(off)).toBeGreaterThan(0);
    // It comes after the shared ring rule, so it wins at equal specificity or better.
    expect(panelCss.indexOf(`${open}:focus-visible`)).toBeGreaterThan(panelCss.indexOf("button.kb-panel__handle:focus-visible"));
  });
});
