// ASKBAR - what a live row says about its question beside the question itself: whether kb is sure that it still
// stands, and how many more wait behind it. Both are optional on the wire (an older daemon sends neither), so
// they are read here and nowhere else. Pure.

import type { LiveStatusRow } from "../../api/sessions";

/** What is said when the question may have been answered in a way that kb does not see. */
export const UNSURE_WORDS = "May still be waiting for you";

/** What is said to a press on a question that is no longer there. */
export const ALREADY_ANSWERED = "Already answered";
/** The same to a press that was an answer. */
export const ANSWERED_UNSENT = "Already answered. Nothing was sent.";
/** Said when a card of the Dispatch board can answer no more while its session still waits. */
export const CARD_CLOSED = "This card is closed. Nothing was sent. Look at the terminal.";

export interface AskFacts {
  unsure: boolean;
  /** Questions that wait behind this one. */
  more: number;
}

export function askFacts(row: LiveStatusRow): AskFacts {
  const x = row as unknown as { asks_unsure?: unknown; asks_more?: unknown };
  const more = Number.isSafeInteger(x.asks_more) && (x.asks_more as number) > 0 ? (x.asks_more as number) : 0;
  return { unsure: x.asks_unsure === true, more };
}

/** "and 1 more" / "and 3 more"; empty for none. */
export function moreWords(more: number | undefined): string {
  return more !== undefined && more > 0 ? `and ${more} more` : "";
}

/** The session waits for the person. One that has ended keeps its last flag, and asks nothing. */
export function rowAsks(row: LiveStatusRow | null | undefined): row is LiveStatusRow {
  return row?.blocked === true && row.state !== "presumed_ended" && row.state !== "finished";
}

/** The row asks, and kb is sure of it. */
export function surelyAsks(row: LiveStatusRow | null | undefined): row is LiveStatusRow {
  return rowAsks(row) && !askFacts(row).unsure;
}
