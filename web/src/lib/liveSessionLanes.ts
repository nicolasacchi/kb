// Who holds the ball in a live session (design
// docs/research/kb-live-sessions-cockpit-2026-08.html §3): the predicates and
// the two counts every attention surface shares. Pure and `now`-independent
// but for `awaitsAgents`. The rows themselves are ordered and drawn by the
// Terminals page (`terminal/hub/elsewhere.ts`, `terminal/hub/runState.ts`).
//
// A `stalled` row is still the agent's: silence is no evidence to the
// contrary. A `cold` one is still the operator's, only older. An ended row
// (`finished`, `presumed_ended`) asks for nothing.

import type { LiveStatusRow } from "../api/sessions";

/// How many sessions are blocked on the operator right now (a permission
/// prompt or a question): the first number of the header chip. 8 h of silence
/// (`presumed_ended`) ends the claim.
export function blockedCount(rows: readonly LiveStatusRow[]): number {
  return rows.filter((r) => r.blocked === true && (r.state === "working" || r.state === "stalled")).length;
}

/// How many sessions wait for the operator's next words. One that goes on by
/// itself when its background agents report is not one of them.
export function waitingCount(rows: readonly LiveStatusRow[]): number {
  return rows.filter((r) => r.state === "cold" || (r.state === "waiting" && !isResuming(r))).length;
}

/// AH7 — a `waiting` row whose turn_end reported background AGENTS still
/// running: the harness will wake the session itself. Shells never count.
export function isResuming(row: Pick<LiveStatusRow, "state" | "background">): boolean {
  return row.state === "waiting" && (row.background?.agent ?? 0) > 0;
}

/// BGDONE — how long a turn that left background agents running is not called
/// finished. A harness that never wakes would otherwise tell nobody.
export const AGENTS_WAIT_SECS = 3600;

/// BGDONE — whether the end of this turn is not yet news: background agents
/// still work and the report is less than [`AGENTS_WAIT_SECS`] old. Every
/// "finished" mark, list and notice asks this.
export function awaitsAgents(
  row: Pick<LiveStatusRow, "state" | "background" | "since_unix">,
  nowUnix: number,
): boolean {
  return isResuming(row) && nowUnix - row.since_unix < AGENTS_WAIT_SECS;
}

export const STALLED_LABEL = "stalled?";
export const STALLED_TITLE =
  "the agent still holds the turn, but this is well past any plausible single tool call — silence is not evidence it's actually waiting on you";
