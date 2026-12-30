// The one answer to "does this terminal wait for the person", for every list, counter and notice. Pure.
//
// The daemon's live row holds the open questions of a session; the terminals list only copies it, at another
// pace. So where a live row is there it alone counts, for the question and for the state, and the list's own word
// counts only for a terminal that has none.

import type { LiveState } from "../api/generated/LiveState";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import type { TermRow } from "../api/terms";

type Live = Pick<LiveStatusRow, "blocked" | "state"> | null | undefined;

/** The agent of this terminal waits for an answer now, as far as the page knows. */
export function termAsks(term: Pick<TermRow, "blocked">, live: Live): boolean {
  return live ? live.blocked === true : term.blocked === true;
}

/** What its session does; null when nobody says. */
export function termState(term: Pick<TermRow, "state">, live: Live): LiveState | null {
  return live?.state ?? term.state ?? null;
}

/** The words for a question kb cannot confirm, wherever a question is named. */
export const UNSURE_COPY = "May still be waiting for you";

export interface AskFacts {
  /** kb cannot confirm that it still asks. */
  unsure: boolean;
  /** A person stopped the turn: it did not finish. */
  stopped: boolean;
}

/** Facts a daemon may not send yet. */
export function askFacts(row: object | null | undefined): AskFacts {
  const r = (row ?? {}) as { asks_unsure?: unknown; stopped?: unknown };
  return { unsure: r.asks_unsure === true, stopped: r.stopped === true };
}
