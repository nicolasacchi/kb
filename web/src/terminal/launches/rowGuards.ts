// One press on a saved launch starts a process, so a press that was not meant
// for the row must not count: the repeat of a held key whose first press put the
// focus there, and a tap on a row that has just come under the finger.

import { useCallback, useLayoutEffect, useRef, type KeyboardEvent, type MouseEvent } from "react";
import type { TermLaunch } from "./launchesApi";

/** How long the rows must have stood still before a pointer may start one. */
export const SETTLE_MS = 500;

/**
 * For `onKeyDownCapture` around the rows: the repeats of a held Enter or Space
 * press nothing (a held Space in a text field still types).
 */
export function ignoreHeldPress(e: KeyboardEvent): void {
  if (!e.repeat || (e.key !== "Enter" && (e.key !== " " || e.target instanceof HTMLInputElement))) return;
  e.preventDefault();
  e.stopPropagation();
}

/**
 * Whether a click on a row counts: not while the list has only just appeared,
 * or changed which rows it has. A click made with a key (`detail` 0) always
 * does: the focus stays on its row when the rows move.
 */
export function useSettledClick(items: readonly TermLaunch[]): (e: MouseEvent) => boolean {
  const ids = items.map((l) => l.id).join(" ");
  const since = useRef(0);
  useLayoutEffect(() => {
    since.current = performance.now();
  }, [ids]);
  return useCallback((e) => e.detail === 0 || performance.now() - since.current >= SETTLE_MS, []);
}
