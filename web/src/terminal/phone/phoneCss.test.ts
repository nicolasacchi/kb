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
const SESSIONS = read("../../styles/sessions.css");
const DEFINING = `${allCss(abs("../../"))}\n${allCss(abs("../../../../ui/src"))}`;

/** The body of the first rule whose selector list is exactly `sel` (comments stripped). */
function rule(css: string, sel: string): string {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const i = stripped.indexOf(`${sel} {`);
  if (i < 0) throw new Error(`no rule for ${sel}`);
  return stripped.slice(i, stripped.indexOf("}", i));
}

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
    expect(rule(FILES.phone, ".kb-term-phone__sub")).toContain("font-size: var(--drv-fs-sub)");
    expect(rule(FILES.phone, ".kb-term-phone__bar,\n.kb-term-read__bar")).toContain("font-size: var(--drv-fs)");
  });

  it("the dock's bottom padding clears the home indicator, and the sheet releases its own inset while the dock shows", () => {
    expect(rule(FILES.drive, ".kb-drive")).toMatch(/padding:[^;]*max\(var\(--pad-2\), env\(safe-area-inset-bottom, 0px\)\)/);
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
    expect(rule(FILES.palette, ".kb-cmdp--rail .kb-cmdp__row,\n.kb-cmdp--sheet .kb-cmdp__row")).toContain("min-height: var(--touch-min)");
  });

  it("drive.css drops the sheet title in landscape and keeps the head to one row", () => {
    const b = block(FILES.drive);
    expect(b).toMatch(/\.kb-drive__cmdsheet-title \{\s*display: none;/);
    expect(b).toMatch(/\.kb-drive__cmdsheet-head \{\s*padding-block: 0;/);
  });
});

describe("BPHONE sessions-page terminals list padding (.kb-ses__terms)", () => {
  it("drops the list's own inline gutter on a phone", () => {
    expect(SESSIONS).toMatch(/@media \(max-width: 860px\) \{\s*\.kb-ses__terms \{\s*padding-inline: 0;/);
  });
});

describe("PHINPREF drive.css: the switch is inline and the hint is height-gated", () => {
  const plain = FILES.drive.replace(/\/\*[\s\S]*?\*\//g, "");

  it("the head row never wraps, Fit and the switch never shrink, the chip ellipsizes", () => {
    expect(rule(FILES.drive, ".kb-drive__head > .kb-drive__key")).toContain("flex: none");
    expect(rule(FILES.drive, ".kb-drive__head > .kb-drive__chip")).toContain("text-overflow: ellipsis");
    expect(plain).toMatch(/\.kb-drive__head \{\s*flex-wrap: nowrap;/);
    expect(rule(FILES.drive, ".kb-drive__direct-toggle")).toContain("min-height: var(--touch-min)");
  });

  it("the hint is hidden by default and shown only at >= 700 px tall (a landscape phone is under 600)", () => {
    expect(rule(FILES.drive, ".kb-drive__hint")).toContain("display: none");
    expect(plain).toMatch(/@media \(min-height: 700px\) \{\s*\.kb-drive__hint \{\s*display: flex;/);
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

  it("the chip hides below 380 px, ABOVE the landscape blocks; Fit and the switch never hide", () => {
    const at = drive.indexOf("@media (max-width: 379px)");
    expect(at).toBeGreaterThan(0);
    expect(at).toBeLessThan(drive.lastIndexOf("@media (pointer: coarse) and (orientation: landscape)"));
    const block = drive.slice(at, drive.indexOf("}\n}", at) + 3);
    expect(block).toContain(".kb-drive__head > .kb-drive__chip");
    expect(block).toMatch(/display:\s*none/);
    expect(block).not.toContain("kb-drive__direct-toggle");
    expect(block).not.toContain("kb-drive-fit");
  });

  it("the landscape Fit is hidden by default and shown (floating, inside the pane corner) only in the LAST landscape block", () => {
    expect(rule(FILES.drive, ".kb-drive__fit-land")).toContain("display: none");
    const last = drive.slice(drive.lastIndexOf("@media"));
    expect(last.startsWith("@media (pointer: coarse) and (orientation: landscape) and (max-height: 599px) {")).toBe(true);
    expect(last).toMatch(/\.kb-drive__fit-land \{\s*display: block;\s*position: absolute;\s*left: var\(--pad-2\);\s*bottom: 100%;/);
    // The head row is still folded away there (the reason Fit needs its own control).
    expect(plainOf(FILES.phone)).toMatch(/\.kb-drive \.kb-drive__head \{\s*display: none;/);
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
    expect(rule(drive, ".kb-drive__long")).toContain("var(--kb-drive-long-room");
    expect(rule(drive, ".kb-drive__long")).toContain("var(--kb-term-vvh");
  });

  it("the Read Find button keeps a 44 px target above terminal.css's coarse 40 px rule", () => {
    expect(rule(FILES.phone, ".kb-term-read__bar .kb-term-read__findbtn")).toContain("min-height: var(--touch-min)");
  });

  it("the Read find row wraps instead of clipping on a narrow phone", () => {
    expect(rule(FILES.phone, ".kb-term-read__find")).toContain("flex-wrap: wrap");
    expect(FILES.phone.replace(/\/\*[\s\S]*?\*\//g, "")).toMatch(/\.kb-term-read__bar \{\s*flex-wrap: wrap;/);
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
