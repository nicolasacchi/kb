// TERMNOTIFY - the pure core: which terminals other than those on screen
// just asked for the operator or finished a turn. No React, no DOM, no clock,
// no query layer; the host feeds it snapshots it already joined.

import type { LiveState } from "../../api/generated/LiveState";

export interface AttnRow {
  termId: string;
  /** Bound session id; null for a terminal with no verified binding. */
  sid: string | null;
  state: LiveState | null;
  blocked: boolean;
  /** When the open question was asked (unix seconds), where the read says it. */
  askedAt?: number;
  /** The newest question this page has seen on the terminal ({@link keepAsked}). */
  asked?: number;
  /** A person stopped the turn: it is over, but it did not finish. */
  stopped?: boolean;
  /** The turn ended but background agents still work (`awaitsAgents`): not finished yet. */
  agents: boolean;
  /** The pane is dead: ended terminals never notify. */
  ended: boolean;
  /** The operator's own label, else the scrubbed live title, else the fallback; project basename only. */
  title: string;
  project: string;
}

export type AttnEvent =
  | { kind: "asks" | "finished"; termId: string; title: string; project: string }
  | { kind: "summary"; count: number; asks: number; finished: number };

/** More than this many events in one derive call fold into one summary. */
export const MAX_INDIVIDUAL = 3;

const WORKING = new Set<LiveState>(["working", "stalled"]);
const TURN_END = new Set<LiveState>(["waiting", "finished"]);

/** No terminal is on screen. */
export const NONE_VIEWED: ReadonlySet<string> = new Set();

/** `viewed`: the terminals on screen, one or two. What the reader is looking at notifies nobody. */
function eligible(r: AttnRow, viewed: ReadonlySet<string>): boolean {
  if (viewed.has(r.termId)) return false;
  // An unbound terminal (no session id) is judged by its pane alone: see unboundEnded.
  return r.sid === null || !r.ended;
}

/**
 * NOTIFYWIRE limit: a terminal with no bound session id has no live-status row
 * (the join is by session id), so it has no ask or turn signal at all. The one
 * thing its own term row still says is `pane_dead`; "alive then dead" is
 * reported as finished. Never asks, never working/waiting.
 */
function unboundEnded(r: AttnRow, p: AttnRow): boolean {
  return r.sid === null && r.ended && !p.ended;
}

/**
 * The snapshot to judge and to keep as the next baseline, given the terminals
 * whose holder did not answer this read (`stale`, pane not known dead). The
 * runner calls a holder stale after ONE missed 2 s probe and the next read may
 * find it alive again, so a stale read says nothing new about the terminal: it
 * stands in as the row it was in `prev`, unchanged. Whatever happened across
 * the gap is then judged once, against the last real row, when a real row
 * returns (blocked across the gap still asks; already asked does not ask
 * twice). A terminal never seen before is left out until it answers.
 */
export function holdStale(
  prev: readonly AttnRow[] | null,
  next: readonly AttnRow[],
  stale: ReadonlySet<string>,
): readonly AttnRow[] {
  if (stale.size === 0) return next;
  const before = new Map<string, AttnRow>();
  if (prev !== null) for (const r of prev) if (!before.has(r.termId)) before.set(r.termId, r);
  const out: AttnRow[] = [];
  for (const r of next) {
    if (!stale.has(r.termId)) {
      out.push(r);
      continue;
    }
    const was = before.get(r.termId);
    if (was !== undefined) out.push(was);
  }
  return out;
}

/**
 * `next` with the newest question seen so far on each terminal. A daemon that
 * restarted shows a session without its question until the session says it again,
 * with the time it had: that is the same question, not one more. A question that
 * is snoozed is forgotten, because it asks again when it wakes.
 */
export function keepAsked(
  prev: readonly AttnRow[] | null,
  next: readonly AttnRow[],
  snoozed: { has(sid: string): boolean },
): readonly AttnRow[] {
  const before = new Map((prev ?? []).map((r) => [r.termId, r.asked]));
  return next.map((r) => {
    if (r.sid !== null && snoozed.has(r.sid)) return { ...r, asked: undefined };
    const now = r.blocked ? r.askedAt : undefined;
    const was = before.get(r.termId);
    return { ...r, asked: now === undefined || (was !== undefined && was > now) ? was : now };
  });
}

/** The question of `r` is one that `p` had seen already. */
function askedBefore(r: AttnRow, p: AttnRow): boolean {
  return r.askedAt !== undefined && p.asked !== undefined && r.askedAt <= p.asked;
}

/** It asked already, and what it asks now was asked later: another question. */
function asksAnew(r: AttnRow, p: AttnRow): boolean {
  return p.blocked && r.askedAt !== undefined && p.asked !== undefined && r.askedAt > p.asked;
}

/**
 * `prev === null` (first snapshot, or a reset after a resync/error) never
 * emits. A transition is judged per terminal id between the two snapshots, so
 * the same state seen again emits nothing.
 */
export type TermEvent = Extract<AttnEvent, { termId: string }>;

/** The individual, ordered transitions (asks first, then by id), before coalescing. */
export function transitions(
  prev: readonly AttnRow[] | null,
  next: readonly AttnRow[],
  viewed: ReadonlySet<string>,
): TermEvent[] {
  if (prev === null) return [];
  const before = new Map<string, AttnRow>();
  for (const r of prev) if (!before.has(r.termId)) before.set(r.termId, r);
  const seen = new Set<string>();
  const found: TermEvent[] = [];
  for (const r of next) {
    if (seen.has(r.termId)) continue;
    seen.add(r.termId);
    if (!eligible(r, viewed)) continue;
    const p = before.get(r.termId);
    if (p === undefined || p.ended) continue; // appeared in this snapshot: baseline only
    const base = { termId: r.termId, title: r.title, project: r.project };
    if (r.sid === null) {
      if (unboundEnded(r, p)) found.push({ kind: "finished", ...base });
      continue;
    }
    if (r.blocked) {
      if ((!p.blocked && !askedBefore(r, p)) || asksAnew(r, p)) found.push({ kind: "asks", ...base });
    } else if (
      p.state !== null &&
      r.state !== null &&
      !r.agents &&
      r.stopped !== true &&
      // After the agents, the turn that hears from them may be too short to be seen working.
      (WORKING.has(p.state) || p.agents) &&
      TURN_END.has(r.state)
    ) {
      found.push({ kind: "finished", ...base });
    }
  }
  found.sort((a, b) =>
    a.kind !== b.kind ? (a.kind === "asks" ? -1 : 1) : a.termId < b.termId ? -1 : a.termId > b.termId ? 1 : 0,
  );
  return found;
}

export function deriveAttention(
  prev: readonly AttnRow[] | null,
  next: readonly AttnRow[],
  viewed: ReadonlySet<string>,
): { events: AttnEvent[] } {
  return { events: fold(transitions(prev, next, viewed)) };
}

/** One notice for each, or one for all of a burst. */
export function fold(found: readonly TermEvent[]): AttnEvent[] {
  if (found.length <= MAX_INDIVIDUAL) return [...found];
  const asks = found.filter((e) => e.kind === "asks").length;
  return [{ kind: "summary", count: found.length, asks, finished: found.length - asks }];
}
