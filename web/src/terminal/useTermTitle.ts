// TERMUI — one terminal's automatic name and run state, read off the shared
// switcher rows (`useSwitchRows`: the `["terms"]` and live-status caches plus
// the browser prefs). Fetches nothing of its own. The result keeps its identity
// until the name, its source or the run state changes, so a beat on another
// terminal never re-renders a consumer's memoised subtree.

import { useMemo } from "react";
import type { RunState, TitleSource } from "./hub/runState";
import { useSwitchRows } from "./hub/useSwitchRows";

export interface TermTitle {
  title: string;
  /** Which rung of the name ladder produced `title`; `"fallback"` means no real name is known yet. */
  source: TitleSource;
  /** Null when the list cannot say: a stale row counts as ended there, but only its holder did not answer. */
  run: RunState | null;
}

/** Null while the terminal has no row (not listed yet, or gone). */
export function useTermTitle(termId: string): TermTitle | null {
  const rows = useSwitchRows();
  const row = termId === "" ? undefined : rows.find((r) => r.term.id === termId);
  const title = row?.title;
  const source = row?.titleSource;
  const run = row && !(row.run === "ended" && row.term.stale) ? row.run : null;
  return useMemo(
    () => (title === undefined || source === undefined ? null : { title, source, run }),
    [title, source, run],
  );
}
