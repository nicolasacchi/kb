// TERMUI — the one run-state vocabulary every terminal surface shares (hub
// page, switcher column, mini rails, header, peek card, charts). Pure: no
// React, no DOM, no clock. The state itself still comes only from the daemon
// (harness beats through live-status, plus the pane facts of the term row);
// this module only names it. A pin is NOT a run state: a pinned terminal is
// still working or idle, and says so.

import type { LiveState } from "../../api/generated/LiveState";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

/**
 * needs     the harness is blocked on the operator (permission, question, plan)
 * working   the harness reports a turn in progress
 * stalled   a turn is in progress but the harness has been silent for a while
 * idle      nothing in progress: the turn ended, or the session went quiet
 * starting  a live pane with no session bound yet (no beat has linked it)
 * ended     the pane is dead (the program exited), or its holder no longer answers
 */
export type RunState = "needs" | "working" | "stalled" | "idle" | "starting" | "ended";

/** Attention order: the first entry wins a rollup and leads a tally. */
export const RUN_STATES: readonly RunState[] = ["needs", "working", "stalled", "idle", "starting", "ended"];

/** The word every surface shows beside the mark (a state is never colour or shape alone). */
export const RUN_LABEL: Readonly<Record<RunState, string>> = {
  needs: "needs you",
  working: "working",
  stalled: "stalled",
  idle: "idle",
  starting: "starting",
  ended: "ended",
};

export interface RunInput {
  /** `TermRow.pane_dead`, or a stale row (the holder does not answer). */
  paneDead: boolean;
  /** It waits for the person (`termAsks` in `../asks.ts`). */
  blocked: boolean;
  /** The live row's derived state, else the term row's, else null. */
  state: LiveState | null;
  /** A session is bound to the terminal (verified `session_id`). */
  bound: boolean;
}

export function runOf(i: RunInput): RunState {
  if (i.paneDead) return "ended";
  if (i.blocked) return "needs";
  if (i.state === "working") return "working";
  if (i.state === "stalled") return "stalled";
  if (!i.bound && i.state === null) return "starting";
  return "idle";
}

/** The run state of a bare live-status row (no terminal facts): never `starting` or `ended`. */
export function runOfLive(row: { state: LiveState; blocked: boolean }): Exclude<RunState, "starting" | "ended"> {
  if (row.blocked) return "needs";
  if (row.state === "working") return "working";
  if (row.state === "stalled") return "stalled";
  return "idle";
}

/** A session that a program reports as running now: not a saved one, not one that went quiet or ended. A quiet one can still run: `place` says so. */
export function runningNow(row: Pick<LiveStatusRow, "source" | "state">): boolean {
  return row.source === "hook" && (row.state === "working" || row.state === "stalled" || row.state === "waiting");
}

/** The most urgent state of a group (a project, the whole list), or null for an empty one. */
export function worstRun(runs: readonly RunState[]): RunState | null {
  for (const s of RUN_STATES) if (runs.includes(s)) return s;
  return null;
}

export function countRuns(runs: readonly RunState[]): Record<RunState, number> {
  const out: Record<RunState, number> = { needs: 0, working: 0, stalled: 0, idle: 0, starting: 0, ended: 0 };
  for (const r of runs) out[r] += 1;
  return out;
}

/** What a terminal is doing now (or last did), as display text and a few typed facts. */
export interface TermActivity {
  run: RunState;
  /** One plain-text line: the pending request, the tool in flight, the last line of the turn, or the exit. */
  headline: string;
  /** Which fact produced `headline`. */
  source: "request" | "tool" | "last_line" | "state" | "exit";
  /** Unix seconds the current run state began; null when unknown (an ended pane has no end time). */
  since: number | null;
  /** The most recent tool the harness started (name only), when reported. */
  tool: string | null;
  model: string | null;
  branch: string | null;
  /** Harness-reported context use, 0..100. */
  contextPct: number | null;
  costUsd: number | null;
  /** Background agents/shells the harness reported in flight at the turn end. */
  background: number;
  /** Ended panes only. */
  exitCode: number | null;
}

/** Which rung of the name ladder produced a row's title. */
export type TitleSource = "label" | "native" | "osc" | "derived" | "memory" | "fallback";
