// BA11Y — the rail's focus rings, pinned as source (jsdom has no layout or paint).
// Node environment on purpose, like vis2Css.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const css = read("./termShell.css");

/** The body of the rule whose selector list ends with `sel`. */
function rule(sel: string, sheet = css): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
  return new RegExp(`(?:^|[},])\\s*${esc}\\s*\\{([^}]*)\\}`, "m").exec(sheet)?.[1] ?? "";
}

describe("tab count badges stay clear of the glyph", () => {
  const TABS: [file: string, box: string, icon: string, badge: string][] = [
    ["./termShell.css", ".kb-termshell__tab", ".kb-termshell__tab-icon", ".kb-termshell__badge"],
    ["./rail/mini/miniRail.css", ".kb-minirail__btn", ".kb-minirail__icon", ".kb-minirail__badge"],
  ];
  for (const [file, box, icon, badge] of TABS) {
    it(`${badge} is placed from the button's corner, not from the 14 px glyph's`, () => {
      const sheet = read(file);
      expect(rule(box, sheet)).toMatch(/position:\s*relative/);
      expect(rule(icon, sheet)).toMatch(/display:\s*inline-flex/);
      expect(rule(icon, sheet)).not.toMatch(/position:/);
      const b = rule(badge, sheet);
      expect(b).toMatch(/position:\s*absolute/);
      expect(b).toMatch(/top:\s*calc\(var\(--pad-1\) \* -1 - 1px\)/);
      expect(b).toMatch(/right:\s*calc\(var\(--pad-1\) \* -1 - 1px\)/);
      // 12 px of digits and the border: a taller line reaches down into the glyph.
      expect(b).toMatch(/line-height:\s*1;/);
    });
  }
});

describe("the tab bodies' scroller", () => {
  it("holds the absolute boxes of its content: outside it they would make the page scroll", () => {
    const panel = rule(".kb-termshell__panel");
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
    expect(rule(".kb-termshell__handle")).toMatch(/min-width:\s*28px/);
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

  it("on a landscape phone the open panels sheet takes nearly the whole visual viewport, and only the tab body gives way", () => {
    const land = css.slice(css.indexOf(LAND));
    const inLand = (sel: string): string => land.slice(land.indexOf(`  ${sel} {`)).split("}", 1)[0] ?? "";
    expect(css).toContain(LAND);
    expect(inLand('.kb-termshell__sheet[data-open="1"]')).toMatch(/max-height:\s*calc\(100dvh - var\(--pad-3\)\);/);
    expect(inLand('.kb-termshell__sheet[data-open="1"][data-kb-keyboard]')).toMatch(/max-height:\s*var\(--kb-term-vvh, 100dvh\);/);
    // The handle is the sheet's Close.
    expect(rule(".kb-termshell__handle")).toMatch(/flex:\s*none/);
    expect(inLand(".kb-termshell__sheet-body > .kb-termshell__tabs")).toMatch(/flex:\s*none/);
    const body = inLand(".kb-termshell__sheet-body > .kb-termshell__panel");
    expect(body).toMatch(/flex:\s*0 1 auto/);
    expect(body).toMatch(/max-height:\s*none/);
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
    const ring = rule(".kb-termshell__panel:focus-visible");
    expect(ring).toMatch(/outline:\s*2px solid var\(--accent\)/);
    for (const c of ["tab", "toggle", "handle", "shrink"]) {
      expect(css, c).toMatch(new RegExp(`\\.kb-termshell__${c}:focus-visible,`));
    }
  });

  it("the selected tab's ring stands off its accent border instead of sitting on it", () => {
    // The selected tab is accent-bordered at rest: an inset accent ring on it is no visible change.
    expect(css).toMatch(/\.kb-termshell__tab\[aria-selected="true"\]\s*\{\s*border-color:\s*var\(--accent\)/);
    const off = /outline-offset:\s*(-?\d+)px/.exec(rule('.kb-termshell__tab[aria-selected="true"]:focus-visible'))?.[1];
    expect(off, "the selected tab's own outline-offset").toBeDefined();
    expect(Number(off)).toBeGreaterThan(0);
    // It comes after the shared ring rule, so it wins at equal specificity or better.
    expect(css.indexOf('.kb-termshell__tab[aria-selected="true"]:focus-visible')).toBeGreaterThan(css.indexOf(".kb-termshell__panel:focus-visible"));
  });
});
