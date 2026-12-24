// PHONEMIN — Find on the phone: the entry the Drive dock's Commands sheet offers, and the pure
// helpers the find bar shares with its tests. Reuses `../find.ts` (the desktop Find's search).

import { createContext, useContext } from "react";
import { countHits, type FindHit, type FindLineSource } from "../find";
import { shortCountNote, type HistoryState } from "../shortHistory";

export interface PhoneFind {
  /** Open the find bar above the dock (Watch mode only; a no-op elsewhere). */
  open: () => void;
}

/** Provided by PhoneTerminal around the dock; null outside it (a bare dock mount has no Find). */
export const PhoneFindContext = createContext<PhoneFind | null>(null);

export function usePhoneFind(): PhoneFind | null {
  return useContext(PhoneFindContext);
}

/** 1-based position of `hit` among every occurrence of `query` in reading order (0 when it is not one). */
export function hitIndex(source: FindLineSource, query: string, hit: FindHit): number {
  if (query === "") return 0;
  let n = 0;
  for (let y = 0; y <= hit.line && y < source.length; y += 1) {
    const text = source.lineToString(y);
    let idx = text.indexOf(query);
    while (idx >= 0) {
      n += 1;
      if (y === hit.line && idx === hit.col) return n;
      idx = text.indexOf(query, idx + 1);
    }
  }
  return 0;
}

/**
 * The note beside the field: the count for a fresh query, `i/n` once a match is current. Over a short
 * history a place in the list means nothing yet: the count, and what it covers.
 */
export function findNote(source: FindLineSource, query: string, hit: FindHit | null, history: HistoryState = "whole"): string {
  if (query === "") return "";
  const total = countHits(source, query);
  if (history !== "whole") return shortCountNote(total, history);
  if (hit === null) return total === 0 ? "0 matches" : `${total} ${total === 1 ? "match" : "matches"}`;
  return `${hitIndex(source, query, hit)}/${total}`;
}
