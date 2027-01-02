// BPHONE - the phone chrome's stylesheet contract, pinned as source (jsdom has no layout; the
// real boxes are measured by the phone e2e specs, the look by the BSNAP baselines).

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(path: string, o: { withFileTypes: true }): Array<{ name: string; isDirectory(): boolean }>;
};
const abs = (rel: string): string => decodeURIComponent(new URL(rel, import.meta.url).pathname);
const read = (rel: string): string => fs.readFileSync(abs(rel), "utf8");

/** Every stylesheet under a directory (the same search set as `lint:css-vars`). */
function allCss(dir: string): string {
  let out = "";
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "node_modules") continue;
    const p = `${dir}/${e.name}`;
    if (e.isDirectory()) out += allCss(p);
    else if (e.name.endsWith(".css")) out += `${fs.readFileSync(p, "utf8")}\n`;
  }
  return out;
}

/** Names set from TypeScript at runtime (a per-element custom property), not declared in a sheet. */
const SET_FROM_TS = new Set(["--kb-term-vvh", "--kb-drive-long-room"]);

const FILES = {
  drive: read("./drive.css"),
  phone: read("./phone.css"),
  palette: read("../commands/palette/palette.css"),
};
const DEFINING = `${allCss(abs("../../"))}\n${allCss(abs("../../../../ui/src"))}`;

/** The body of the first rule whose selector list is exactly `sel` (comments stripped). */
function rule(css: string, sel: string): string {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const i = stripped.indexOf(`${sel} {`);
  if (i < 0) throw new Error(`no rule for ${sel}`);
  return stripped.slice(i, stripped.indexOf("}", i));
}

describe("the phone grid keeps its last columns", () => {
  it("xterm's own scrollbar (an overlay over the grid's right edge) is not drawn in the phone view", () => {
    expect(rule(FILES.phone, "[data-kb-term-viewport] .xterm-scrollable-element > .scrollbar")).toContain("display: none");
  });

  it("the screen clips xterm's parked textarea: it cannot keep a grid that fits panned", () => {
    expect(rule(FILES.phone, "[data-kb-term-viewport] .xterm-screen")).toMatch(/overflow: hidden;\s*overflow: clip;/);
  });

  it("two fingers do not zoom the page from the panel; a page that is zoomed already gets its way back", () => {
    expect(rule(FILES.phone, "[data-kb-term-root]:not([data-kb-page-zoomed])")).toContain("touch-action: pan-x pan-y");
    expect(rule(FILES.phone, "[data-kb-term-root][data-kb-page-zoomed] .kb-term-phone__bar")).toContain("touch-action: manipulation");
  });

  it("the sheet keeps clear of the notch at the sides too", () => {
    const sheet = rule(FILES.phone, ".kb-sheet:has([data-kb-term-root])");
    for (const side of ["top", "right", "bottom", "left"]) expect(sheet).toContain(`env(safe-area-inset-${side}, 0)`);
  });
});

describe("the browser cannot scroll the phone grid up or down to show the input's caret", () => {
  it("the watch and the viewport clip: a hidden box would still scroll, and nothing would scroll it back", () => {
    expect(rule(FILES.phone, ".kb-term-phone__watch")).toMatch(/overflow: hidden;\s*overflow: clip;/);
    expect(rule(FILES.phone, "\n[data-kb-term-viewport]")).toContain("overflow-y: clip");
  });
});

describe("BPHONE stylesheets: no literals, every var() resolves", () => {
  for (const [name, css] of Object.entries(FILES)) {
    it(`${name}: no hex colour and no px/rem font-size literal`, () => {
      const plain = css.replace(/\/\*[\s\S]*?\*\//g, "");
      expect(plain.match(/#[0-9a-fA-F]{3,8}\b/g) ?? []).toEqual([]);
      expect(plain.match(/font-size:\s*[\d.]+(px|rem)\b/g) ?? []).toEqual([]);
    });

    it(`${name}: every custom-property reference names a declared one`, () => {
      const used = new Set([...css.matchAll(/var\((--[a-z0-9-]+)/gi)].map((m) => m[1]));
      expect(used.size).toBeGreaterThan(0);
      for (const v of used) if (!SET_FROM_TS.has(v)) expect(DEFINING, v).toMatch(new RegExp(`${v}\\s*:`));
    });
  }
});

describe("BPHONE drive.css", () => {
  it("keys and Send are at least the touch minimum", () => {
    const keys = rule(FILES.drive, ".kb-drive__key,\n.kb-drive__send");
    expect(keys).toContain("min-height: var(--touch-min)");
    expect(keys).toContain("min-width: var(--touch-min)");
    expect(rule(FILES.phone, ".kb-term-phone__btn")).toContain("min-height: var(--touch-min)");
  });

  it("the panel's buttons wear the app's face, by a rule weaker than any class", () => {
    expect(rule(FILES.drive, ":where(.kb-term-phone) button")).toContain("font-family: inherit");
  });

  it("keys have a pressed state and a focus-visible ring; the Ctrl states still win over :active", () => {
    expect(FILES.drive).toMatch(/\.kb-drive__key:active:not\(:disabled\)/);
    expect(FILES.drive).toMatch(/\.kb-drive__key:focus-visible/);
    expect(FILES.phone).toMatch(/\.kb-term-phone__btn:focus-visible/);
    // Armed and locked are accent states (PHIN2): still declared.
    expect(rule(FILES.drive, '.kb-drive__key--mod[data-mod="armed"],\n.kb-drive__key--mod[data-mod="armed"]:active:not(:disabled)')).toContain("var(--accent-bg)");
    expect(rule(FILES.drive, '.kb-drive__key--mod[data-mod="locked"],\n.kb-drive__key--mod[data-mod="locked"]:active:not(:disabled)')).toContain("var(--accent)");
  });

  it("the pressed Ctrl states outrank the generic :active rule by specificity, and armed vs locked stay distinct pressed", () => {
    // Specificity (a, b, c) packed as a*10000 + b*100 + c: classes/attributes/pseudo-classes count in b.
    const spec = (sel: string): number => {
      const flat = sel.replace(/:not\(([^)]*)\)/g, " $1 ");
      const b = (flat.match(/\.[\w-]+|\[[^\]]+\]|:(?!:)[\w-]+/g) ?? []).length;
      return b * 100;
    };
    const generic = ".kb-drive__key:active:not(:disabled)";
    for (const mod of ["armed", "locked"]) {
      const base = `.kb-drive__key--mod[data-mod="${mod}"]`;
      const pressed = `${base}:active:not(:disabled)`;
      expect(spec(pressed), mod).toBeGreaterThan(spec(generic));
      expect(spec(base), mod).toBeLessThanOrEqual(spec(generic)); // proves the base alone would lose
      // The pressed selector shares the base's rule list, so it carries the same look.
      expect(rule(FILES.drive, `${base},\n${pressed}`), mod).toContain("var(--accent-bg)");
    }
    const both = (m: string): string => {
      const b = `.kb-drive__key--mod[data-mod="${m}"]`;
      return rule(FILES.drive, `${b},\n${b}:active:not(:disabled)`);
    };
    const locked = both("locked");
    const armed = both("armed");
    expect(locked).toContain("border-width: calc(var(--drv-bw) * 2)");
    expect(armed).not.toContain("border-width");
    expect(locked).toContain("font-weight: 600");
  });

  it("one radius, gap, border and type-step token set serves keys, chips, the composer and the title bar", () => {
    const tokens = rule(FILES.drive, ".kb-drive,\n.kb-term-phone");
    for (const t of ["--drv-radius", "--drv-gap", "--drv-bw", "--drv-fs", "--drv-fs-sub"]) expect(tokens).toContain(`${t}:`);
    for (const sel of [".kb-drive__key,\n.kb-drive__send", ".kb-drive__input", ".kb-drive__chip"]) {
      expect(rule(FILES.drive, sel), sel).toContain("border-radius: var(--drv-radius)");
    }
    expect(rule(FILES.drive, ".kb-drive__chip")).toContain("font-size: var(--drv-fs-sub)");
    expect(rule(FILES.phone, ".kb-term-phone__btn")).toContain("border-radius: var(--drv-radius)");
    expect(rule(FILES.phone, ".kb-term-phone__statusline")).toContain("font-size: var(--fs-xs)");
    expect(rule(FILES.phone, ".kb-term-phone__ib")).toContain("border-radius: var(--radius-md)");
    expect(rule(FILES.phone, ".kb-term-phone__bar,\n.kb-term-read__bar")).toContain("font-size: var(--drv-fs)");
  });

  it("the dock's bottom padding clears the home indicator, and the sheet releases its own inset while the dock shows", () => {
    expect(rule(FILES.drive, ".kb-drive")).toMatch(/padding:[^;]*max\(calc\(var\(--pad-1\) \/ 2\), env\(safe-area-inset-bottom, 0px\)\)/);
    expect(FILES.phone).toMatch(/\.kb-sheet:has\(\[data-kb-term-root\] > div:not\(\[hidden\]\) > \.kb-drive\) \{\s*padding-bottom: 0;/);
  });

  it("the key bar wrap is the positioning box of the floating sheet", () => {
    expect(rule(FILES.drive, ".kb-drive__keybar-wrap")).toContain("position: relative");
    expect(rule(FILES.drive, ".kb-drive__cmdsheet")).toContain("position: absolute");
  });
});

describe("BPHONE landscape command sheet", () => {
  const LAND = "@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {";
  const block = (css: string): string => css.slice(css.lastIndexOf(LAND));

  it("palette.css folds the sheet variant: one-line rows, no group heads or descriptions, the toggle rides the head row", () => {
    const b = block(FILES.palette);
    expect(b).toContain(".kb-cmdp--sheet .kb-cmdp__ghead");
    expect(b).toMatch(/\.kb-cmdp--sheet \.kb-cmdp__row \{\s*flex-wrap: nowrap;/);
    expect(b).toMatch(/\.kb-cmdp--sheet \.kb-cmdp__searchtoggle \{\s*position: absolute;/);
    // The row keeps its 44 px touch height (the portrait sheet rule is untouched).
    expect(rule(FILES.palette, ".kb-cmdp--sheet .kb-cmdp__row")).toContain("min-height: var(--touch-min)");
  });

  it("drive.css drops the sheet title in landscape and keeps the head to one row", () => {
    const b = block(FILES.drive);
    expect(b).toMatch(/\.kb-drive__cmdsheet-title \{\s*display: none;/);
    expect(b).toMatch(/\.kb-drive__cmdsheet-head \{\s*padding-block: 0;/);
  });
});

describe("the phone dock over a soft keyboard", () => {
  const LAND = "@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {";
  const KEYBOARD = "body:has(.kb-termshell__sheet[data-kb-keyboard])";
  const plain = FILES.drive.replace(/\/\*[\s\S]*?\*\//g, "");
  const land = plain.slice(plain.lastIndexOf(LAND));

  it("the commands sheet is held to the visual viewport, less the rows it stands on", () => {
    expect(rule(FILES.drive, ".kb-drive__cmdsheet")).toContain("max-height: min(50dvh, 22rem, calc(var(--kb-term-vvh, 100dvh) - var(--touch-min) * 2.25))");
    expect(rule(FILES.drive, ".kb-drive:has(> .kb-drive__composer) .kb-drive__cmdsheet")).toContain("var(--kb-term-vvh, 100dvh) - var(--touch-min) * 4)");
    expect(rule(FILES.drive, ".kb-drive:has(> .kb-drive__composer .kb-drive__attached) .kb-drive__cmdsheet")).toContain("var(--kb-term-vvh, 100dvh) - var(--touch-min) * 5)");
    // Landscape: up to the title bar, whose state mark is all that says that the agent asks.
    expect(rule(land, `${KEYBOARD} .kb-drive .kb-drive__cmdsheet`)).toContain("max-height: calc(var(--kb-term-vvh, 100dvh) - var(--touch-min) - 1px)");
  });

  it("landscape: the floating Fit goes under Find and over a keyboard", () => {
    expect(rule(land, "body:has(:is(.kb-term-phone__find, .kb-termshell__sheet[data-kb-keyboard])) .kb-drive__fit-land")).toContain("display: none");
  });

  it("landscape: the key bar gives way to answer keys, to the Long message sheet and to Find, never to a prompt that has no keys", () => {
    const gone = rule(
      land,
      `${KEYBOARD} .kb-drive__choice[data-mode="keys"] ~ .kb-drive__keybar-wrap .kb-drive__keybar,\n  ${KEYBOARD} .kb-drive__long-host ~ .kb-drive__keybar-wrap .kb-drive__keybar,\n  ${KEYBOARD} .kb-term-phone__find ~ div :is(.kb-drive__keybar, .kb-drive > .kb-drive__composer)`,
    );
    expect(gone).toContain("display: none");
    expect(rule(land, `${KEYBOARD} .kb-drive__choice`)).toContain("min-height: var(--touch-min)");
    // The hint-only prompt keeps its live region.
    expect(rule(land, `${KEYBOARD} .kb-drive__choice[data-mode="readonly"]`)).not.toContain("display");
  });

  it("landscape: a passing answer floats on the dock's edge, the standing sentence is only announced", () => {
    const line = `${KEYBOARD} .kb-drive > .kb-drive__composer > .kb-drive__caption`;
    expect(rule(land, line)).toContain("position: absolute");
    const standing = rule(land, `${line}[data-standing]`);
    expect(standing).toContain("clip-path: inset(50%)");
    // `display: none` would take the live region away.
    expect(standing).not.toContain("display");
  });

  it("landscape: the composer keeps at least one whole row", () => {
    expect(rule(land, `${KEYBOARD} .kb-drive__composer .kb-drive__input`)).toMatch(/max-height: clamp\(var\(--touch-min\), /);
  });
});

describe("PHINPREF drive.css: the switch is a key and the hint is a toast", () => {
  const plainOf = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
  const plain = plainOf(FILES.drive);

  it("PHUI-TERM: there is no head row, no grid chip and no switch row any more; the switch is a key of the bar", () => {
    for (const gone of [".kb-drive__head", ".kb-drive__direct {", ".kb-drive__chip-grid"]) expect(plain, gone).not.toContain(gone);
    expect(plain).not.toMatch(/@media \(max-width: 379px\)/);
    expect(rule(FILES.drive, ".kb-drive__direct-toggle")).toContain("flex: none");
    expect(rule(FILES.drive, ".kb-drive__key,\n.kb-drive__send")).toContain("min-height: var(--touch-min)");
    expect(plainOf(FILES.phone)).not.toMatch(/\.kb-drive \.kb-drive__head/);
  });

  it("the one-time hint is a toast: out of flow, above the whole dock, never takes a tap, and hidden on a landscape phone", () => {
    const hint = rule(FILES.drive, ".kb-drive__hint");
    expect(hint).toContain("position: absolute");
    expect(hint).toContain("bottom: 100%");
    expect(hint).toContain("pointer-events: none");
    expect(hint).not.toContain("display: none");
    // Its box is the dock, not the key bar's wrap: over the wrap it would lie on the answer keys.
    expect(rule(FILES.drive, ".kb-drive:has(.kb-drive__hint)")).toContain("position: relative");
    expect(rule(FILES.drive, ".kb-drive:has(.kb-drive__hint) .kb-drive__keybar-wrap")).toContain("position: static");
    expect(plain).toMatch(/@media \(pointer: coarse\) and \(orientation: landscape\) and \(max-height: 599px\) \{\s*\.kb-drive \{\s*position: relative;\s*\}\s*\.kb-drive__hint \{\s*display: none;/);
    // No landscape rule can show it again.
    expect(plain.slice(plain.lastIndexOf("@media (pointer: coarse) and (orientation: landscape)"))).not.toContain(".kb-drive__hint");
  });

  it("the BPHONE landscape block is still the last media block of the sheet", () => {
    const last = plain.slice(plain.lastIndexOf("@media"));
    expect(last.startsWith("@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {")).toBe(true);
    expect(last).toContain(".kb-drive__cmdsheet-title");
  });
});

describe("PHONEMIN stylesheets", () => {
  const plainOf = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
  const shell = read("../termShell.css");
  const touch = read("./sheetTouch.css");
  const drive = plainOf(FILES.drive);

  it("the phone needs strip starts at the measured header bottom, never at a bare safe-area inset", () => {
    const body = rule(shell, '.kb-termshell[data-kb-term-layout="phone"] .kb-termshell__needs');
    expect(body).toContain("position: fixed");
    expect(body).toMatch(/top:\s*var\(--kb-needs-top,/);
    expect(body).not.toMatch(/top:\s*env\(/);
    // The expanded card scrolls inside the room under the header instead of running past the viewport bottom.
    expect(body).toMatch(/max-height:\s*min\(40dvh, calc\(100dvh - var\(--kb-needs-top, 0px\)/);
  });

  it("the landscape Fit is hidden by default and shown (floating, inside the pane corner) only in the LAST landscape block", () => {
    expect(rule(FILES.drive, ".kb-drive__fit-land")).toContain("display: none");
    const last = drive.slice(drive.lastIndexOf("@media"));
    expect(last.startsWith("@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {")).toBe(true);
    expect(last).toMatch(/\.kb-drive__fit-land \{\s*display: block;\s*position: absolute;\s*left: var\(--pad-2\);\s*bottom: 100%;/);
    // The dock has no Fit row at all (it is a More row), so a landscape phone gets its own floating control.
  });

  it("the sheet and header touch rules raise buttons, links and summaries to the touch minimum", () => {
    const plain = plainOf(touch);
    expect(plain).toMatch(/min-height: var\(--touch-min\);\s*min-width: var\(--touch-min\);/);
    for (const sel of ['.kb-termshell[data-kb-term-layout="phone"] .kb-termshell__sheet-body :is(button, a[href], summary', '[role="tab"]', ".kb-term-phone :is(.kb-term-phone__bar, .kb-term-phone__extra)", ".kb-term-switcher__pop"]) {
      expect(plain, sel).toContain(sel);
    }
    // It raises minimums only: no width or height is ever set.
    expect(plain).not.toMatch(/[^-]height:\s*(?!1px)\d/);
    expect(plain).not.toMatch(/[^-]width:\s*(?!1px)\d/);
  });

  it("the find field's focus ring stays inside the field, clear of the match count beside it", () => {
    expect(rule(FILES.phone, ".kb-term-phone__find-input:focus-visible")).toMatch(/outline-offset: calc\(var\(--drv-bw\) \* -2\)/);
  });

  it("the Read bar's caption wraps instead of losing the snapshot's time", () => {
    const caption = rule(FILES.phone, ".kb-term-read__bar > .kb-term-read__caption");
    expect(caption).toContain("white-space: normal");
    expect(caption).toContain("flex-basis: min-content");
  });

  it("the find bar's controls are 44 px and its field is at least 16 px", () => {
    const phone = plainOf(FILES.phone);
    expect(phone).toMatch(/\.kb-term-phone__find-input \{[^}]*min-height: var\(--touch-min\)/);
    expect(phone).toMatch(/\.kb-term-phone__find-input \{[^}]*font-size: max\(var\(--fs-lg\), 16px\)/);
  });
});

describe("PHONEMIN2 stylesheet contract", () => {
  const drive = FILES.drive.replace(/\/\*[\s\S]*?\*\//g, "");

  it("the StatusPill yields to the open Long sheet, on the phone only, above the landscape blocks", () => {
    const at = drive.indexOf("body:has(.kb-drive__long) .pill-container");
    expect(at).toBeGreaterThan(0);
    const open = drive.lastIndexOf("@media", at);
    expect(drive.slice(open, at)).toMatch(/^@media \(max-width: 860px\), \(pointer: coarse\) \{\s*$/);
    expect(drive.slice(at, drive.indexOf("}", at))).toContain("display: none");
    // the landscape block stays the LAST media block of the sheet
    expect(at).toBeLessThan(drive.lastIndexOf("@media (pointer: coarse) and (orientation: landscape)"));
    expect(drive.slice(drive.lastIndexOf("@media")).startsWith("@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {")).toBe(true);
  });

  it("the Long sheet's max-height is also bounded by the measured room above the dock", () => {
    expect(rule(drive, "\n.kb-drive__long")).toContain("var(--kb-drive-long-room");
    expect(rule(drive, "\n.kb-drive__long")).toContain("var(--kb-term-vvh");
  });

  it("the status pill yields while a phone panel is open (Enter, Send and the Read and Conversation verbs live under its corners)", () => {
    const at = drive.indexOf("body:has([data-kb-term-root]) .pill-container");
    expect(at).toBeGreaterThan(0);
    expect(drive.slice(at, drive.indexOf("}", at))).toContain("display: none");
    // Still the phone-only media block, and the Long-sheet hide rule stays the first rule in it.
    const open = drive.lastIndexOf("@media", at);
    expect(drive.slice(open, at)).toMatch(/^@media \(max-width: 860px\), \(pointer: coarse\) \{\s*body:has\(\.kb-drive__long\) \.pill-container \{\s*display: none;\s*\}\s*$/);
  });

  it("the Read Find button keeps a 44 px target above terminal.css's coarse 40 px rule", () => {
    expect(rule(FILES.phone, ".kb-term-read__bar .kb-term-read__findbtn")).toContain("min-height: var(--touch-min)");
  });

  it("the Read find row wraps instead of clipping on a narrow phone", () => {
    expect(rule(FILES.phone, ".kb-term-read__find")).toContain("flex-wrap: wrap");
    expect(FILES.phone.replace(/\/\*[\s\S]*?\*\//g, "")).toMatch(/\.kb-term-read__bar \{\s*flex-wrap: wrap;/);
  });
});

// PHUI-TERM - the numbers the layout probe measures, pinned as source (jsdom has no layout).
describe("PHUI-TERM stylesheet contract", () => {
  const plainOf = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, "");
  const phone = plainOf(FILES.phone);
  const drive = plainOf(FILES.drive);
  const touch = plainOf(read("./sheetTouch.css"));

  it("the title bar is one 45 px row (44 plus the hairline) and the icon buttons are 44x44", () => {
    expect(rule(FILES.phone, ".kb-term-phone__bar.kb-term-phone__tb")).toContain("height: calc(var(--touch-min) + 1px)");
    const ib = rule(FILES.phone, ".kb-term-phone__ib");
    expect(ib).toContain("width: var(--touch-min)");
    expect(ib).toContain("height: var(--touch-min)");
    // A pressed or open icon button has a fill AND an underline.
    const on = rule(FILES.phone, '.kb-term-phone__ib[aria-pressed="true"],\n.kb-term-phone__ib[aria-expanded="true"]');
    expect(on).toContain("color-mix");
    expect(on).toContain("box-shadow: inset 0 -2px 0 var(--accent)");
    expect(read("../terminal.css")).toMatch(/@media \(pointer: coarse\) \{\s*\.kb-term-phone__ib \{\s*min-height: var\(--touch-min\);/);
    // The tablet's 40 px rule is untouched and does not include the new class.
    expect(rule(read("../terminal.css"), ".kb-term__btn,\n  .kb-term-phone__btn,\n  .kb-term__more > summary")).toContain("min-height: 40px");
  });

  it("the name block is itself the one touch target (sheetTouch raises role=button controls in the bar to 44 px, and it already is)", () => {
    expect(touch).toContain('[role="button"]');
    expect(rule(FILES.phone, ".kb-term-phone__nameblock")).toContain("align-self: stretch");
    expect(phone).not.toContain("kb-term-phone__namebtn");
  });

  it("the name block gets the room: it flexes and ellipsizes; the context bar is 3 px and turns warn", () => {
    expect(rule(FILES.phone, ".kb-term-phone__nameblock")).toContain("flex: 1 1 0");
    expect(rule(FILES.phone, ".kb-term-phone__nameblock")).toContain("min-width: 0");
    expect(rule(FILES.phone, ".kb-term-phone__title")).toContain("text-overflow: ellipsis");
    expect(rule(FILES.phone, ".kb-term-phone__title")).toContain("font-weight: 600");
    expect(rule(FILES.phone, ".kb-term-phone__line")).toContain("font-family: var(--font-mono)");
    expect(rule(FILES.phone, ".kb-term-phone__ctx")).toContain("height: 3px");
    expect(rule(FILES.phone, '.kb-term-phone__ctx[data-warn="1"] .kb-term-phone__ctx-fill')).toContain("var(--warn)");
  });

  it("the switcher cell is one 44 px column, and its text trigger is clipped to it until it is icon-only", () => {
    expect(rule(FILES.phone, ".kb-term-phone__tb-switch")).toContain("width: var(--touch-min)");
    expect(rule(FILES.phone, ".kb-term-phone__tb-switch .kb-term-switcher__btn")).toContain("max-width: var(--touch-min)");
  });

  it("the More sheet is a bottom panel over the terminal: at most 75% of the visual viewport, 48 px rows, never in flow", () => {
    const panel = rule(FILES.phone, ".kb-term-more");
    expect(panel).toContain("position: absolute");
    expect(panel).toContain("bottom: 0");
    expect(panel).toContain("max-height: calc(var(--kb-term-vvh, 100%) * 0.75)");
    expect(rule(FILES.phone, ".kb-term-more__row")).toContain("min-height: 48px");
    // A landscape phone has ~300 px for the sheet: rows drop to the 44 px touch minimum there.
    expect(phone).toMatch(/@media \(pointer: coarse\) and \(orientation: landscape\) and \(max-height: 599px\) \{\s*\.kb-term-more__row,\s*\.kb-term-more__guide-row \{\s*min-height: var\(--touch-min\);/);
    expect(rule(FILES.phone, ".kb-term-more__step")).toContain("width: var(--touch-min)");
    expect(rule(FILES.phone, ".kb-term-more__scrim")).toContain("position: absolute");
    // The terminal root is the box it is positioned in.
    expect(rule(FILES.phone, "[data-kb-term-root]")).toContain("position: relative");
    // Motion is off under reduced motion: the slide is only declared inside no-preference.
    expect(phone).toMatch(/@media \(prefers-reduced-motion: no-preference\) \{\s*\.kb-term-more \{\s*animation:/);
    expect(rule(FILES.phone, ".kb-term-more")).not.toContain("animation");
  });

  it("the dock rows: replies 44 (a 32 px pill), keys 48, choice bar 52, composer line 48 with a 44 px field", () => {
    expect(rule(FILES.drive, ".kb-drive__replies")).toContain("min-height: var(--touch-min)");
    expect(rule(FILES.drive, ".kb-drive__reply")).toContain("min-height: 32px");
    expect(rule(FILES.drive, ".kb-drive__reply")).toContain("border-radius: var(--radius-pill)");
    expect(rule(FILES.drive, ".kb-drive__keybar")).toContain("min-height: 48px");
    expect(rule(FILES.drive, ".kb-drive__choice")).toContain("min-height: 52px");
    expect(rule(FILES.drive, ".kb-drive__composer-line")).toContain("min-height: 48px");
    expect(rule(FILES.drive, ".kb-drive__input")).toContain("min-height: var(--touch-min)");
    expect(rule(FILES.drive, ".kb-drive__input")).toContain("max-height: 120px");
    expect(rule(FILES.drive, ".kb-drive__caption")).toContain("min-height: 20px");
    // No row-to-row gap and no top padding in the dock: each row is its own cell.
    expect(rule(FILES.drive, ".kb-drive")).toContain("gap: 0");
    expect(rule(FILES.drive, ".kb-drive__keysep")).toContain("width: var(--drv-bw)");
  });

  it("Enter is the accent key only through data-primary, and the pressed Type directly key has a fill and an underline", () => {
    expect(drive).toMatch(/\.kb-drive__keybar \.kb-drive__key\[data-primary="1"\] \{\s*background: var\(--accent\);/);
    const t = rule(FILES.drive, '.kb-drive__keybar .kb-drive__direct-toggle[aria-pressed="true"]');
    expect(t).toContain("color-mix");
    expect(t).toContain("box-shadow");
  });

  it("the pane's empty band above a short grid still belongs to the viewport (taps and drags reach the scroller)", () => {
    const wrap = rule(FILES.phone, ".kb-term-phone__wrap");
    expect(wrap).toContain("flex: 1 0 auto");
    expect(wrap).toContain("display: flex");
    const vp = rule(FILES.phone, "[data-kb-term-viewport]");
    expect(vp).toContain("display: flex");
    expect(vp).toContain("justify-content: flex-end");
    expect(vp).toContain("flex: none");
  });

  it("an empty replies or guard slot takes no room", () => {
    expect(rule(FILES.drive, ".kb-drive__guard-slot:empty,\n.kb-drive__replies-slot:empty")).toContain("display: none");
  });
});

describe("KBDSUGG: the password proxy draws no reveal eye or autofill badge", () => {
  it("inputProxy.css hides both pseudo-elements", () => {
    const css = read("./inputProxy.css");
    const body = rule(
      css,
      ".kb-term-input::-ms-reveal,\n.kb-term-input::-webkit-credentials-auto-fill-button",
    );
    expect(body).toMatch(/display:\s*none\s*!important/);
  });
});

describe("the composer brings its own styles", () => {
  // The To review page loads drive.css without phone.css: a class only phone.css knew showed its hidden hint there
  // and left the text field 40 px.
  it("every class of the composer is in drive.css", () => {
    const used = new Set(read("./Composer.tsx").match(/\bkb-drive__[a-z-]+/g) ?? []);
    expect(used.size).toBeGreaterThan(5);
    for (const name of used) expect(FILES.drive, name).toMatch(new RegExp(`\\.${name}(?![a-z-])`));
  });
});
