// TERMSTYLES - the colours of a terminal, for React: what the box around it wears, and the live setting.

import { useEffect, useSyncExternalStore } from "react";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { chooseKind, showsTerminal } from "./liveLook";
import { coloursLabel } from "./moreVerbs";
import type { MoreItem } from "./phone/moreItem";
import { styleThemeId, terminalColours, terminalKind, terminalThemeId, type TerminalColours, type TerminalKind, type TerminalStyle } from "./termStyles";
import "./termLook.css";

// The app's theme and the terminal's own settings raise the same event (termStyles.ts).
function subscribe(cb: () => void): () => void {
  window.addEventListener(THEME_APPLIED_EVENT, cb);
  return () => window.removeEventListener(THEME_APPLIED_EVENT, cb);
}

export interface TerminalLook {
  kind: TerminalKind;
  /**
   * For the box that holds the terminal: with another theme than the page's, everything in it (the state
   * card, the Conversation view and its controls) wears that theme too, so no text of the app's ink stands
   * on the terminal's ground. `className` starts with a space, or is empty.
   */
  className: string;
  attrs: { "data-kb-term-look": TerminalKind; "data-kbc-theme"?: string };
}

/** For the panel that shows the terminal: it is on screen while this is mounted (`liveLook.ts`). */
export function useTerminalLook(termId: string): TerminalLook {
  useEffect(() => showsTerminal(termId), [termId]);
  const kind = useSyncExternalStore(subscribe, () => terminalKind(termId));
  // A string, so an event that changed nothing renders nothing.
  const other = useSyncExternalStore(subscribe, () => {
    const t = terminalThemeId(termId);
    return t.other ? (t.id ?? "") : "";
  });
  return {
    kind,
    className: other ? " kbc-scope" : "",
    attrs: other ? { "data-kb-term-look": kind, "data-kbc-theme": other } : { "data-kb-term-look": kind },
  };
}

/** The phone's row for it. The panel that shows the terminal adds it, so every page that opens one has it. */
export function coloursItem(termId: string, kind: TerminalKind): MoreItem {
  return { id: "colours", label: coloursLabel(kind), icon: "Contrast", onSelect: () => chooseKind(termId, kind === "dark" ? "light" : "dark") };
}

/** The setting, live. */
export function useTerminalColours(): TerminalColours {
  return useSyncExternalStore(subscribe, terminalColours);
}

/** The page's theme as it stands, live: for a sample of "Same as the app". */
export function usePageTheme(): string {
  return useSyncExternalStore(subscribe, () => document.documentElement.getAttribute("data-kbc-theme") ?? "");
}

/** The theme a style stands for, live: a look that had to be loaded shows when it is here. */
export function useStyleTheme(style: TerminalStyle, kind: TerminalKind): string | null {
  return useSyncExternalStore(subscribe, () => styleThemeId(style, kind));
}
