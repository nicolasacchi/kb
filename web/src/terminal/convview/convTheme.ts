// CVLOOK - the Conversation view wears the terminal's own colours and face. The colours
// are exactly what the panel hands xterm (`terminalTheme`, the SAME function, the SAME
// ANSI derivation), exposed as `--kbcv-*` custom properties on the view's root so the
// stylesheet can use them as its palette. Re-read when the SPA theme changes. The type
// import of xterm is erased: this module links no terminal emulator.

import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import type { ITheme } from "@xterm/xterm";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { FLOOR_TEXT, repairContrast, toHex, type Rgb } from "@kb/ui/themes/derive";
import { terminalTheme } from "../termStyles";
import { readTheme } from "../theme";

const ANSI_SLOTS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

/** The custom properties for one terminal theme. A colour the theme does not name is left out (the stylesheet default stands). */
export function convThemeVars(theme: ITheme): Record<string, string> {
  const out: Record<string, string> = {};
  if (theme.background) out["--kbcv-bg"] = theme.background;
  if (theme.foreground) out["--kbcv-fg"] = theme.foreground;
  if (theme.cursor) out["--kbcv-accent"] = theme.cursor;
  if (theme.selectionBackground) out["--kbcv-sel"] = theme.selectionBackground;
  ANSI_SLOTS.forEach((slot, i) => {
    const v = theme[slot];
    if (v) out[`--kbcv-ansi-${i}`] = v;
  });
  return Object.assign(out, readable(theme));
}

/** The shares the stylesheets mix by themselves, in percent (convContrast.test.ts holds the two together). */
const DIM_PCT = 72;
const BAND_PCT = 13;
const TINT_PCT = 7;
const TINT_2_PCT = 10;
const CALLOUT_PCT = 9;
const DIFF_PCT = 12;
/** What a colour may lose of its contrast when it is written as a hex. */
const HEX_SLACK = 0.05;

/**
 * What a theme needs changed so its text still reads (4.5:1); nothing where the stylesheet's own shares
 * and the terminal's own colours do.
 *   - The band under a prompt gets less accent, then secondary text more ink: the least that holds on
 *     the ground, on a tinted row and on that band.
 *   - The terminal's colours are made to read on its ground, which leaves no room for a tint. Text in
 *     one of them on a tinted ground wears `--kbcv-tone-N`: the same hue, moved away from the ground.
 *   - A diff line's text (red, green) and Confirm (the accent) stand on a ground no other text in their
 *     colour has: they get a tone of their own.
 *   - A callout's ground gets less of its tone, so its text, secondary text and links read on it.
 */
function readable(theme: ITheme): Record<string, string> {
  const [bg, fg, accent] = [theme.background, theme.foreground, theme.cursor].map((c) => (c ? parseColor(c) : null));
  if (!bg || !fg) return {};
  const reads = (text: Channels, ground: Channels): boolean => contrastRatio(text, ground) >= FLOOR_TEXT;
  let band = BAND_PCT;
  if (accent && reads(fg, bg)) while (!reads(fg, mixSrgb(accent, bg, band))) band -= 1;
  const grounds = [bg, mixSrgb(fg, bg, TINT_PCT)];
  if (accent) grounds.push(mixSrgb(accent, bg, band));
  let dim = DIM_PCT;
  while (dim < 100 && !grounds.every((g) => reads(mixSrgb(fg, bg, dim), g))) dim += 1;
  const out: Record<string, string> = {};
  if (band !== BAND_PCT) out["--kbcv-band-mix"] = `${band}%`;
  if (dim !== DIM_PCT) out["--kbcv-dim-mix"] = `${dim}%`;

  const rgb = ([r, g, b]: Channels): Rgb => ({ r, g, b });
  const appearance = luminance(bg) > luminance(fg) ? "light" : "dark";
  const legible = (text: Rgb, on: Rgb[]): Rgb => repairContrast(text, on, FLOOR_TEXT + HEX_SLACK, appearance);
  const tint = rgb(grounds[1]);
  const tint2 = rgb(mixSrgb(fg, bg, TINT_2_PCT));
  // Blue is also a table's header, and a link in a prompt.
  const blueGrounds = [tint, tint2, ...grounds.slice(2).map(rgb)];
  const tones: Channels[] = [];
  const inCallout = [fg, mixSrgb(fg, bg, dim)];
  for (let slot = 1; slot <= 6; slot += 1) {
    const own = parseColor(theme[ANSI_SLOTS[slot]] ?? "");
    if (!own) continue;
    const from = rgb(own);
    let tone = from;
    // A callout's ground is mixed from its own tone, so it follows: a few passes settle it.
    for (let pass = 0; pass < 4; pass += 1) {
      const callout = rgb(mixSrgb([tone.r, tone.g, tone.b], bg, CALLOUT_PCT));
      const next = legible(tone, [...(slot === 4 ? blueGrounds : [tint]), callout]);
      if (next === tone) break;
      tone = next;
    }
    if (tone !== from) out[`--kbcv-tone-${slot}`] = toHex(tone);
    tones.push([tone.r, tone.g, tone.b]);
    if (slot === 4) inCallout.push([tone.r, tone.g, tone.b]);
    if (slot <= 2) {
      const line = legible(tone, [rgb(mixSrgb([tone.r, tone.g, tone.b], grounds[1], DIFF_PCT))]);
      if (line !== tone) out[slot === 1 ? "--kbcv-diff-del" : "--kbcv-diff-add"] = toHex(line);
    }
  }
  if (accent) {
    const own = rgb(accent);
    const armed = legible(own, [tint2]);
    if (armed !== own) out["--kbcv-armed"] = toHex(armed);
  }
  let callout = CALLOUT_PCT;
  if (reads(fg, bg)) while (callout > 0 && tones.some((t) => !inCallout.every((text) => reads(text, mixSrgb(t, bg, callout))))) callout -= 1;
  if (callout !== CALLOUT_PCT) out["--kbcv-callout-mix"] = `${callout}%`;
  return out;
}

type TermSeam = HTMLElement & { __kbTerm?: { options?: { theme?: ITheme } } };

/**
 * CVLOOK2: the theme the panel handed the xterm under this view (the profile's palette over the
 * app tokens), read from the live terminal on the nearest ancestor that holds one. Null when there
 * is no live xterm (the phone terminal publishes none),
 * and the view then asks for the terminal's colours itself.
 */
export function readPanelTheme(root: HTMLElement | null): ITheme | null {
  let el = root?.parentElement ?? null;
  for (let depth = 0; el && depth < 8; depth += 1, el = el.parentElement) {
    const host = el.querySelector<TermSeam>("[data-kb-term]");
    const theme = host?.__kbTerm?.options?.theme;
    if (theme && typeof theme === "object" && (theme.background || theme.foreground)) return theme;
  }
  return null;
}

/** Whose colours: those of a terminal, or, with no id, the app's own (a page with answers of several terminals). */
export interface ConvThemeOf {
  termId?: string;
  /** The view stands without its terminal: a live one near it is another terminal, beside it. */
  alone?: boolean;
}

function readVars(root: HTMLElement | null, { termId, alone }: ConvThemeOf): CSSProperties {
  if (typeof document === "undefined") return {};
  try {
    const own = (): ITheme => (termId === undefined ? readTheme(null) : terminalTheme(termId));
    return convThemeVars((alone ? null : readPanelTheme(root)) ?? own()) as unknown as CSSProperties;
  } catch {
    return {};
  }
}

const sameVars = (a: CSSProperties, b: CSSProperties): boolean => {
  const ka = Object.keys(a) as Array<keyof CSSProperties>;
  return ka.length === Object.keys(b).length && ka.every((k) => a[k] === b[k]);
};

/**
 * The view's theme variables: the panel's own xterm theme (so a profile palette shows through),
 * re-read when the view mounts and on `THEME_APPLIED_EVENT`. The panel's listener updates the
 * xterm first when it registered first; a second read on the next frame covers the other order.
 */
export function useConvTheme(rootRef: RefObject<HTMLElement | null>, of: ConvThemeOf = {}): CSSProperties {
  const [vars, setVars] = useState<CSSProperties>(() => readVars(null, of));
  const whose = useRef(of);
  whose.current = of;
  const refresh = (): void => setVars((prev) => {
    const next = readVars(rootRef.current, whose.current);
    return sameVars(prev, next) ? prev : next;
  });
  useLayoutEffect(refresh, [of.termId, of.alone]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    let raf = 0;
    const on = (): void => {
      refresh();
      raf = window.requestAnimationFrame(refresh);
    };
    window.addEventListener(THEME_APPLIED_EVENT, on);
    return () => {
      window.removeEventListener(THEME_APPLIED_EVENT, on);
      window.cancelAnimationFrame(raf);
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  return vars;
}

// ----- contrast (WCAG 2.x) -----

type Channels = [number, number, number];

/** `#rgb`, `#rrggbb` or `rgb(r, g, b)` as 0-255 channels; null when it is anything else. */
export function parseColor(c: string): [number, number, number] | null {
  const s = c.trim();
  let m = /^#([0-9a-f]{3})$/i.exec(s);
  if (m) return [...m[1]].map((h) => parseInt(h + h, 16)) as [number, number, number];
  m = /^#([0-9a-f]{6})$/i.exec(s);
  if (m) return [0, 2, 4].map((i) => parseInt(m![1].slice(i, i + 2), 16)) as [number, number, number];
  const f = /^rgba?\(\s*(\d+)[ ,]+(\d+)[ ,]+(\d+)/i.exec(s);
  return f ? [Number(f[1]), Number(f[2]), Number(f[3])] : null;
}

/** `color-mix(in srgb, fg pct%, bg)`: the channel-wise blend the stylesheet's `--kbcv-dim` and friends use. */
export function mixSrgb(fg: [number, number, number], bg: [number, number, number], pct: number): [number, number, number] {
  const t = pct / 100;
  return [0, 1, 2].map((i) => fg[i] * t + bg[i] * (1 - t)) as [number, number, number];
}

const lin = (v: number): number => {
  const c = v / 255;
  return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};
const luminance = (c: [number, number, number]): number => 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);

/** WCAG contrast ratio between two colours (1 to 21); 0 when either does not parse. */
export function contrastRatio(fg: string | [number, number, number], bg: string | [number, number, number]): number {
  const a = typeof fg === "string" ? parseColor(fg) : fg;
  const b = typeof bg === "string" ? parseColor(bg) : bg;
  if (!a || !b) return 0;
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}
