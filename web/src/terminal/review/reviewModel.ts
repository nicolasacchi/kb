// What the To review page lists. Pure: no React, no DOM.
//
// Which terminal has something to read is not decided here. The operator's last look (`looked.ts`) and the turn's
// end on the live row say it, by the hub's own rule (`finishedSince`). Only a session nobody looked at in this
// browser has no look to compare with: for that one the hub's "finished" mark speaks (`notify/attention.ts`),
// which this page load made when it saw the turn end.

import { finishedSince } from "../hub/activity";
import type { HubRow } from "../hub/termHub";
import type { TermMarks } from "../notify/attention";
import type { LookedMark } from "../visit";

/** The page's address. No terminal id has an underscore, so it can never be a terminal's. */
export const REVIEW_PATH = "/terminals/_review";

export interface ReviewItem {
  /** Names this end of a turn: the next one of the same terminal is another. */
  readonly key: string;
  readonly row: HubRow;
  readonly sid: string;
  /** Unix seconds the turn ended. */
  readonly finished: number;
}

export type Looks = ReadonlyMap<string, Pick<LookedMark, "at">>;

/** When the turn ended that the operator has not looked at since (unix seconds); null for none. */
function unseenSince(row: HubRow, sid: string, looks: Looks, marks: TermMarks): number | null {
  const look = looks.get(sid);
  if (look !== undefined) return finishedSince(row.run, row.live, look.at);
  return marks[row.term.id]?.finishedUnseen === true ? finishedSince(row.run, row.live, 0) : null;
}

/** The oldest end first, so nothing waits for ever. */
export const byFinish = (a: ReviewItem, b: ReviewItem): number =>
  a.finished - b.finished || (a.row.term.id < b.row.term.id ? -1 : 1);

/** Every terminal with a finished turn that was not looked at. */
export function toReview(rows: readonly HubRow[], looks: Looks, marks: TermMarks): ReviewItem[] {
  const out: ReviewItem[] = [];
  for (const row of rows) {
    const sid = row.term.session_id;
    if (!sid) continue;
    const finished = unseenSince(row, sid, looks, marks);
    if (finished !== null) out.push({ key: `${row.term.id}:${finished}`, row, sid, finished });
  }
  return out.sort(byFinish);
}

/** How many terminals have finished a turn and are not listed because no browser ever looked at them. */
export function neverLooked(rows: readonly HubRow[], looks: Looks, listed: readonly ReviewItem[]): number {
  const ids = new Set(listed.map((i) => i.row.term.id));
  return rows.filter((r) => r.term.session_id && !looks.has(r.term.session_id) && !ids.has(r.term.id) && finishedSince(r.run, r.live, 0) !== null).length;
}

/** The terminals whose agent works now, the longest first. */
export function stillWorking(rows: readonly HubRow[]): HubRow[] {
  return rows
    .filter((r) => r.run === "working" || r.run === "stalled")
    .sort((a, b) => (a.activity.since ?? Infinity) - (b.activity.since ?? Infinity) || (a.term.id < b.term.id ? -1 : 1));
}

/**
 * The hub's marks without the ends that were looked at elsewhere than in the terminal: the notifier takes a mark
 * back only when the terminal itself was in sight. `seen` remembers, by terminal, the end that was looked at, so
 * its mark stays away while the agent works on, and is back when the look is taken back. Changes `seen`. Null when
 * nothing is to be changed.
 */
export function settleMarks(marks: TermMarks, seen: Map<string, number>, rows: readonly HubRow[], looks: Looks): TermMarks | null {
  const next: Record<string, { asks: boolean; finishedUnseen: boolean }> = { ...marks };
  let changed = false;
  const put = (id: string, finishedUnseen: boolean): void => {
    const asks = marks[id]?.asks === true;
    if (asks || finishedUnseen) next[id] = { asks, finishedUnseen };
    else delete next[id];
    changed = true;
  };
  const listed = new Set<string>();
  for (const { term, run, live } of rows) {
    const { id, session_id: sid } = term;
    listed.add(id);
    if (!sid) continue;
    const marked = marks[id]?.finishedUnseen === true;
    // Null while the agent works or asks: what it ended before that is then what `seen` says.
    const ended = finishedSince(run, live, 0);
    if (ended !== null) {
      const look = looks.get(sid);
      if (look !== undefined && look.at >= ended * 1000) {
        if (marked) seen.set(id, ended);
      } else if (seen.get(id) === ended) {
        seen.delete(id);
        if (!marked) put(id, true);
        continue;
      } else seen.delete(id);
    }
    if (marked && seen.has(id)) put(id, false);
  }
  for (const id of [...seen.keys()]) if (!listed.has(id)) seen.delete(id);
  return changed ? next : null;
}
