// CVLOOK - the Conversation view wears the terminal's own colours and face. The colours
// are exactly what the panel hands xterm (`readTheme(null)`, the SAME function, the SAME
// ANSI derivation), exposed as `--kbcv-*` custom properties on the view's root so the
// stylesheet can use them as its palette. Re-read when the SPA theme changes. The type
// import of xterm is erased: this module links no terminal emulator.

import { useEffect, useState, type CSSProperties } from "react";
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

function readVars(): CSSProperties {
  if (typeof document === "undefined") return {};
  try {
    return convThemeVars(readTheme(null)) as unknown as CSSProperties;
  } catch {
    return {};
  }
}

/** The view's theme variables, re-read on `THEME_APPLIED_EVENT`. */
export function useConvTheme(): CSSProperties {
  const [vars, setVars] = useState<CSSProperties>(readVars);
  useEffect(() => {
    const on = (): void => setVars(readVars());
    window.addEventListener(THEME_APPLIED_EVENT, on);
    return () => window.removeEventListener(THEME_APPLIED_EVENT, on);
  }, []);
  return vars;
}

type TermSeam = HTMLElement & { __kbTerm?: { options?: { fontSize?: number } } };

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
