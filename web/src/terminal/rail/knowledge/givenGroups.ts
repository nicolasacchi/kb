// KNOW2 - the list "Given" from the rows of `GET /api/sessions/{sid}/recalls`. Pure.
//
// The server lists the rows of captures first and, after them, what was given since ("served": no `turn_id`, the
// second it was given). It hides a served row that a capture covers.

import type { SessionRecallHit } from "../../../api/generated/SessionRecallHit";
import { memKey } from "./knowledgeRows";

export interface GivenGroups {
  /** What kb gave last, in the order it gave it. */
  last: SessionRecallHit[];
  /** When, unix seconds; null when the capture does not say. */
  at: number | null;
  /** The rest, the newest first. A memory stands once, at its newest place. */
  earlier: SessionRecallHit[];
}

const served = (h: SessionRecallHit): boolean => h.turn_id === undefined && h.recalled_at !== undefined;

/** The newest row: of what was given since the last capture when there is some, else of the captures. */
function newest(rows: readonly SessionRecallHit[]): SessionRecallHit | undefined {
  const since = rows.filter(served);
  return (since.length > 0 ? since : rows).reduce<SessionRecallHit | undefined>((top, r) => (top === undefined || (r.recalled_at ?? 0) >= (top.recalled_at ?? 0) ? r : top), undefined);
}

export function givenGroups(rows: readonly SessionRecallHit[]): GivenGroups {
  const top = newest(rows);
  if (top === undefined) return { last: [], at: null, earlier: [] };
  const inLast = (r: SessionRecallHit): boolean => (served(top) ? served(r) && r.recalled_at === top.recalled_at : r.turn_id === top.turn_id && !served(r));
  const used = new Set(rows.filter((r) => r.used).map(memKey));
  const there = new Set<string>();
  const once = (list: readonly SessionRecallHit[]): SessionRecallHit[] =>
    list.flatMap((r) => {
      const key = memKey(r);
      if (there.has(key)) return [];
      there.add(key);
      return [{ ...r, used: used.has(key) }];
    });
  const last = once(rows.filter(inLast));
  const rest = rows.map((r, i) => ({ r, i })).filter(({ r }) => !inLast(r));
  // The later row of two without a time was given later.
  rest.sort((a, b) => (b.r.recalled_at ?? 0) - (a.r.recalled_at ?? 0) || b.i - a.i);
  return { last, at: top.recalled_at ?? null, earlier: once(rest.map(({ r }) => r)) };
}

const count = (rows: readonly SessionRecallHit[]): Map<string, number> => {
  const n = new Map<string, number>();
  for (const r of rows) n.set(memKey(r), (n.get(memKey(r)) ?? 0) + 1);
  return n;
};

/**
 * How many memories were given since `held` was read. By how often each was given and not by the time: a capture
 * that takes the place of what was served writes other times.
 */
export function givenSince(held: readonly SessionRecallHit[], now: readonly SessionRecallHit[]): number {
  const before = count(held);
  return [...count(now)].filter(([key, n]) => n > (before.get(key) ?? 0)).length;
}
