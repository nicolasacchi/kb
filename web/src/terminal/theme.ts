// FUTERMFIT — the xterm theme, from the Profile's palette when it names one
// and from a theme's tokens otherwise: which theme that is for a terminal is
// `termStyles.ts`'s to say. Selection, inactive selection and the
// cursor accent ALWAYS come from tokens (so the selection is visible on the
// light themes too). The panel re-runs this when the SPA theme changes
// (`THEME_APPLIED_EVENT`), since the tokens it reads are per-theme.

import type { ITheme } from "@xterm/xterm";
import { FLOOR_NONTEXT, FLOOR_TEXT, TERMINAL_SLOTS, contrastRatio, fromOklch, parseHex, repairContrast, toHex, toOklch } from "@kb/ui/themes/derive";
import { deriveAnsi } from "./ansi";

export type TokenSource = Pick<CSSStyleDeclaration, "getPropertyValue">;

/** What a colour may lose of its contrast when it is written as a hex. */
const HEX_SLACK = 0.05;
const LIGHTNESS_STEP = 0.004;

/**
 * The selection of a terminal WITHOUT the keyboard, which is how a Find hit shows (the focus is in
 * the Find box), and the colour of selected text. The selection is the accent's hue at the lightness
 * where it stands off the terminal's ground at 3:1, or as far as leaves room for text on it: in a
 * theme with a mid-tone ground white or black would not reach 4.5:1 on more. The text is the ink,
 * moved away from the ground until it does. The theme says it, not xterm's own contrast repair:
 * that one is off in a terminal that shows pictures. It holds for the focused selection too, which
 * lies closer to the ground. Null when a colour is not a `#rrggbb`.
 */
function selectionColors(background: string, ink: string, accent: string): { ground: string; text: string } | null {
  try {
    const bg = parseHex(background);
    const base = toOklch(bg);
    const appearance = base.l > 0.6 ? "light" : "dark";
    const text = FLOOR_TEXT + HEX_SLACK;
    const extreme = fromOklch({ l: appearance === "light" ? 0 : 1, c: 0, h: 0 });
    const most = contrastRatio(extreme, bg) / text;
    const stands = Math.min(FLOOR_NONTEXT + HEX_SLACK, most);
    const { c, h } = toOklch(parseHex(accent));
    // From the ground's own lightness, with the accent's full colour at every step: near white or
    // black no colour fits, and one that is lost there would not come back.
    let ground = bg;
    let before = bg;
    for (let l = base.l; contrastRatio(ground, bg) < stands && l >= 0 && l <= 1; ) {
      l += appearance === "light" ? -LIGHTNESS_STEP : LIGHTNESS_STEP;
      before = ground;
      ground = fromOklch({ l, c, h });
    }
    // One step too many leaves no text that reads on it.
    if (contrastRatio(extreme, ground) < FLOOR_TEXT) ground = before;
    return { ground: toHex(ground), text: toHex(repairContrast(parseHex(ink), [ground], text, appearance)) };
  } catch {
    return null;
  }
}

function readsOn(colour: string, ground: string): boolean {
  try {
    return contrastRatio(parseHex(colour), parseHex(ground)) >= FLOOR_TEXT;
  } catch {
    return false;
  }
}

const token = (css: TokenSource, name: string): string => css.getPropertyValue(name).trim();

export function readTheme(profileTheme: unknown, css: TokenSource = getComputedStyle(document.documentElement)): ITheme {
  const out: ITheme = {};
  const set = (key: Exclude<keyof ITheme, "extendedAnsi">, value: string): void => {
    if (value) out[key] = value;
  };
  // The ground is the scheme's own page (`--bg`), the one its text colours, and those a program
  // brings along, are made for. The panel colour is greyer in a light theme. The box around the
  // terminal wears the same `--bg` (terminal.css), so no second shade shows.
  set("background", token(css, "--bg"));
  set("foreground", token(css, "--ink"));
  set("cursor", token(css, "--accent"));
  set("cursorAccent", token(css, "--bg"));
  set("selectionBackground", token(css, "--accent-bor"));
  set("selectionInactiveBackground", token(css, "--accent-bor"));
  if (profileTheme !== null && typeof profileTheme === "object") {
    // Only string color slots are honored; unknown keys are dropped.
    const slots = profileTheme as Record<string, unknown>;
    for (const key of ["background", "foreground", "cursor"] as const) {
      const v = slots[key];
      if (typeof v === "string") out[key] = v;
    }
    if (typeof slots.background === "string") out.cursorAccent = slots.background;
  }
  // BANSI — the ANSI 16 follow the theme, judged against the EFFECTIVE
  // background (a Profile palette may override it). No ansi keys unless both
  // colours are known and parseable.
  if (out.background && out.foreground) {
    const ansi = deriveAnsi(css, out.background, out.foreground);
    if (ansi) Object.assign(out, ansi);
    // What the theme states for the terminal alone. It was made for the theme's own page: on another ground, a
    // Profile's, one that does not read there gives way to the derived colour.
    const ground = out.background === token(css, "--bg") ? null : out.background;
    for (const slot of TERMINAL_SLOTS) {
      const value = token(css, `--term-${slot}`);
      if (ground === null || slot === "black" || slot === "selectionBackground" || readsOn(value, ground)) set(slot, value);
    }
    const selection = selectionColors(out.background, out.foreground, token(css, "--accent"));
    if (selection) {
      out.selectionInactiveBackground = selection.ground;
      out.selectionForeground = selection.text;
    }
  }
  return out;
}
