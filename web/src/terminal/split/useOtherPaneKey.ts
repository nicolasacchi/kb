// Shift+F6: the keyboard goes to the other terminal of the page (F6 alone is the way between a terminal and
// its title bar, `barFocus.ts`). Bound only while two are open, on the window and before the program sees it,
// like the switcher's Alt chords. In a window that shows one of them it changes the side.

import { useEffect, useRef } from "react";
import { askFocus } from "../focusIntent";
import { otherPane } from "./splitModel";
import { paneCovered, splitPage } from "./splitPage";

export function isOtherPaneKey(e: Pick<KeyboardEvent, "key" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey">): boolean {
  return e.key === "F6" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey;
}

export function useOtherPaneKey(on: boolean, activate: (id: string) => void): void {
  const latest = useRef(activate);
  latest.current = activate;
  useEffect(() => {
    if (!on) return;
    const onKey = (e: KeyboardEvent): void => {
      if (!isOtherPaneKey(e)) return;
      if ((e.target as Element | null)?.closest?.('[role="dialog"], [aria-modal="true"]')) return;
      const page = splitPage();
      const to = page === null ? null : otherPane(page.ids, page.active);
      if (to === null || paneCovered(to)) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;
      latest.current(to);
      askFocus(to);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [on]);
}
