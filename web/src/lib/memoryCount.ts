// The words for how many memories the Memory page shows. Recall answers with
// at most RECALL_CAP rows, so a full page is never "all of them": it says so,
// and names the real total where one is known.

import { groupedNumber } from "./numberText";

/** The most rows `GET /api/memory/recall` returns (`MAX_LIMIT` in the daemon). */
export const RECALL_CAP = 50;

export type MemoryCount = {
  shown: number;
  /** Every memory in every corpus; null while unknown, or when a filter makes it the wrong number. */
  total: number | null;
  query: string;
  fromSession: boolean;
};

/** True when the page is full, so there may be more memories than it lists. */
export function isCapped(shown: number, fromSession: boolean): boolean {
  return !fromSession && shown >= RECALL_CAP;
}

export function memoryCountText({ shown, total, query, fromSession }: MemoryCount): string {
  const noun = shown === 1 ? "memory" : "memories";
  if (fromSession) return `${shown} ${noun} from this session`;
  const capped = isCapped(shown, fromSession);
  if (query) {
    const quoted = `\u201c${query}\u201d`;
    return capped ? `the ${shown} best matches for ${quoted}` : `${shown} ${noun} for ${quoted}`;
  }
  if (capped && total !== null && total > shown) return `${shown} of ${groupedNumber(total)} memories`;
  return capped ? `the first ${shown} memories` : `${shown} ${noun}`;
}
