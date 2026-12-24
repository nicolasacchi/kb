// A terminal is opened with its newest lines only, so its screen is there soon. The older ones are
// fetched when somebody reads them: at the top of the scroll-back, in Find, in the phone's Read view.
// This module holds what those share: how much history there is, the words for it, and the moment the
// rest is there.

import { useEffect, useRef } from "react";

/** History lines a new session asks for. The tap sends as many after a long absence. */
export const SHORT_HISTORY = 2000;

/**
 * What the terminal holds of its history: all of it, the last SHORT_HISTORY lines (and what was
 * printed since), or those while the rest is on its way.
 */
export type HistoryState = "whole" | "short" | "loading";

/** What a search or a copy covers of a history that is not whole, in words. */
export function coverage(history: "short" | "loading"): string {
  const lines = `last ${SHORT_HISTORY.toLocaleString("en-US")} lines`;
  return history === "loading" ? `${lines}, loading the rest` : `${lines} only`;
}

/**
 * The note of a search that has not seen every line. The number carries a plus, so the count alone
 * (all a tight title bar shows) does not read as final either.
 */
export function shortCountNote(total: number, history: "short" | "loading"): string {
  return `${total}+ ${total === 1 ? "match" : "matches"} in the ${coverage(history)}`;
}

export interface HistoryReader {
  /** The history is short: ask for the rest. */
  need(): void;
  /** Rows the terminal holds now. */
  rows(): number;
  /** All of it is there now, with this many rows more than before: read it again. */
  arrived(added: number): void;
}

/** Keep a reader of the history (while `active`) from missing the older lines. */
export function useWholeHistory(history: HistoryState, active: boolean, reader: HistoryReader): void {
  const latest = useRef(reader);
  latest.current = reader;
  const before = useRef<number | null>(null);
  useEffect(() => {
    if (!active) {
      before.current = null;
    } else if (history === "short") {
      latest.current.need();
    } else if (history === "loading") {
      before.current = latest.current.rows();
    } else if (before.current !== null) {
      const was = before.current;
      before.current = null;
      latest.current.arrived(latest.current.rows() - was);
    }
  }, [history, active]);
}
