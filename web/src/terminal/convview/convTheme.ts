// CVLOOK - the Conversation view wears the terminal's own colours and face. The colours
// are exactly what the panel hands xterm (`readTheme(null)`, the SAME function, the SAME
// ANSI derivation), exposed as `--kbcv-*` custom properties on the view's root so the
// stylesheet can use them as its palette. Re-read when the SPA theme changes. The type
// import of xterm is erased: this module links no terminal emulator.

import { useEffect, useLayoutEffect, useState, type CSSProperties, type RefObject } from "react";
import type { ITheme } from "@xterm/xterm";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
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
  return out;
}

type TermSeam = HTMLElement & { __kbTerm?: { options?: { fontSize?: number; theme?: ITheme } } };

/**
 * CVLOOK2: the theme the panel handed the xterm under this view (the profile's palette over the
 * app tokens), read from the live terminal on the nearest ancestor that holds one: the same walk
 * `readTermFontPx` makes. Null when there is no live xterm (the phone terminal publishes none),
 * and the view then falls back to `readTheme(null)`.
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

function readVars(root: HTMLElement | null): CSSProperties {
  if (typeof document === "undefined") return {};
  try {
    return convThemeVars(readPanelTheme(root) ?? readTheme(null)) as unknown as CSSProperties;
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
export function useConvTheme(rootRef: RefObject<HTMLElement | null>): CSSProperties {
  const [vars, setVars] = useState<CSSProperties>(() => readVars(null));
  const refresh = (): void => setVars((prev) => {
    const next = readVars(rootRef.current);
    return sameVars(prev, next) ? prev : next;
  });
  useLayoutEffect(refresh, []); // eslint-disable-line react-hooks/exhaustive-deps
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

const positive = (n: number): n is number => Number.isFinite(n) && n > 0;

/**
 * The font size (px) of the terminal this view covers, or null when it cannot be read.
 * Walks up from the view to the nearest ancestor that holds the terminal: the phone's
 * viewport publishes `data-kb-term-font` (its pinch-set step), the desktop host's e2e seam
 * holds the live xterm (`options.fontSize`, what the fit sets), and the DOM renderer's rows
 * are the last resort.
 */
export function readTermFontPx(root: HTMLElement | null): number | null {
  let el = root?.parentElement ?? null;
  for (let depth = 0; el && depth < 8; depth += 1, el = el.parentElement) {
    const vp = el.querySelector<HTMLElement>("[data-kb-term-viewport][data-kb-term-font]");
    if (vp) {
      const px = Number(vp.getAttribute("data-kb-term-font"));
      if (positive(px)) return px;
    }
    const host = el.querySelector<TermSeam>("[data-kb-term]");
    const live = host?.__kbTerm?.options?.fontSize;
    if (typeof live === "number" && positive(live)) return live;
    const rows = el.querySelector<HTMLElement>(".xterm-rows");
    if (rows) {
      const px = parseFloat(getComputedStyle(rows).fontSize);
      if (positive(px)) return px;
    }
  }
  return null;
}

// ----- contrast (WCAG 2.x), used by the dim-text test -----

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
