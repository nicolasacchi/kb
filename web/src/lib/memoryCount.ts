// The words for how many memories the Memory page shows. Without a filter the
// daemon pages through all of them and says how many there are. A filter is a
// search: it looks through all of them and answers with the RECALL_CAP best.

import { groupedNumber } from "./numberText";

/** The most rows one `GET /api/memory/recall` returns (`MAX_LIMIT` in the daemon): a page, and a whole search. */
export const RECALL_CAP = 50;

export type MemoryCount = {
  /** The rows that are here. */
  shown: number;
  /** The rows of the whole list; null for a search or a session, which come whole. */
  total: number | null;
  query: string;
  fromSession: boolean;
};

const memories = (n: number) => `${groupedNumber(n)} ${n === 1 ? "memory" : "memories"}`;

/** True when a search filled its answer, so more memories may match than it lists. */
export function isCapped({ shown, query, fromSession }: MemoryCount): boolean {
  return !fromSession && query !== "" && shown >= RECALL_CAP;
}

export function memoryCountText(c: MemoryCount): string {
  const { shown, total, query, fromSession } = c;
  if (fromSession) return `${memories(shown)} from this session`;
  if (query) {
    const quoted = `\u201c${query}\u201d`;
    if (isCapped(c)) return `the ${shown} best matches for ${quoted}`;
    return `${shown} ${shown === 1 ? "matches" : "match"} ${quoted}`;
  }
  if (total !== null && total > shown) return `${groupedNumber(shown)} of ${memories(total)}`;
  return memories(shown);
}

/** What a number that the page works out itself was worked out from: always the rows that are here. */
export function memoryBasisText(c: MemoryCount): string {
  const { shown, total } = c;
  if (isCapped(c)) return `From the ${shown} best matches.`;
  if (total !== null && total > shown) return `From the ${memories(shown)} loaded so far, of ${groupedNumber(total)}.`;
  return shown === 1 ? "From the one memory in this list." : `From all ${memories(shown)} in this list.`;
}
