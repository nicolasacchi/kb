// NOTIFYWIRE - the "finished since you last looked" part of the tab title and
// app badge. Pure.

import type { TermMarks } from "./attention";

/** Terminals that finished a turn and have not been opened since. */
export function finishedUnseenCount(marks: TermMarks): number {
  let n = 0;
  for (const k of Object.keys(marks)) {
    const m = marks[k];
    // A terminal that also asks is already inside the blocked count: never twice.
    if (m.finishedUnseen && !m.asks) n += 1;
  }
  return n;
}

/** Blocked live rows plus finished-unseen terminals that are not asking. */
export function attentionTotal(blockedLive: number, marks: TermMarks): number {
  const b = Number.isFinite(blockedLive) ? Math.max(0, Math.floor(blockedLive)) : 0;
  return b + finishedUnseenCount(marks);
}
