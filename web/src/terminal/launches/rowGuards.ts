// One press on a saved launch starts a process, so a tap on a row that has just
// come under the finger must not count (the held key: `pressGuards.ts`).

import { useCallback, useLayoutEffect, type MouseEvent } from "react";
import { targetsMoved, targetsSettled } from "../pressGuards";
import type { TermLaunch } from "./launchesApi";

/**
 * Whether a click on a row counts: not while the list has only just appeared,
 * or changed which rows it has. A click made with a key (`detail` 0) always
 * does: the focus stays on its row when the rows move.
 */
export function useSettledClick(items: readonly TermLaunch[]): (e: MouseEvent) => boolean {
  const ids = items.map((l) => l.id).join(" ");
  useLayoutEffect(() => {
    targetsMoved();
    return targetsMoved;
  }, [ids]);
  return useCallback((e) => e.detail === 0 || targetsSettled(), []);
}
