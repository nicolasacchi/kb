// TERMUI — the Terminals page's grouping model: one group per project, its
// completed terminals inside it. Pure: no React, no DOM, no clock. The input
// is the filtered, `orderHub`-ordered row list; a group keeps that order in
// both of its lists and only decides which project comes first.

import { isEndedRow } from "./hubActions";
import { RUN_LABEL, RUN_STATES, countRuns, worstRun, type RunState } from "./runState";
import type { HubRow } from "./termHub";

export interface HubGroup {
  /** The rows' shared `project` (the cwd basename). */
  project: string;
  /** Terminals still running, in input order. */
  live: HubRow[];
  /** Completed terminals (pane dead or holder gone), in input order. */
  ended: HubRow[];
  /** The most urgent state among the live rows; "ended" when the project has only completed terminals. */
  run: RunState;
  /** Terminals per state; every completed terminal counts as `ended`. */
  counts: Record<RunState, number>;
}

/**
 * The state a row shows on the page: its run state, except that a terminal
 * whose holder is gone is completed whatever its last report said.
 */
export function hubRun(row: HubRow): RunState {
  return isEndedRow(row) ? "ended" : row.run;
}

const RUN_RANK = Object.fromEntries(RUN_STATES.map((s, i) => [s, i])) as Record<RunState, number>;

interface Building {
  live: HubRow[];
  ended: HubRow[];
  newest: number;
}

/**
 * Groups by project. Order: the project whose `run` is most urgent first
 * (needs you, working, ... only completed last), then the one with the newest
 * terminal, then by project name.
 */
export function groupHub(rows: readonly HubRow[]): HubGroup[] {
  const by = new Map<string, Building>();
  for (const row of rows) {
    let b = by.get(row.project);
    if (b === undefined) {
      b = { live: [], ended: [], newest: Number.NEGATIVE_INFINITY };
      by.set(row.project, b);
    }
    (isEndedRow(row) ? b.ended : b.live).push(row);
    if (row.term.started_unix > b.newest) b.newest = row.term.started_unix;
  }
  const keyed: { group: HubGroup; newest: number }[] = [];
  for (const [project, b] of by) {
    const runs = b.live.map((r) => r.run);
    const counts = countRuns(runs);
    counts.ended = b.ended.length;
    keyed.push({
      group: { project, live: b.live, ended: b.ended, run: worstRun(runs) ?? "ended", counts },
      newest: b.newest,
    });
  }
  keyed.sort((a, b) => {
    const r = RUN_RANK[a.group.run] - RUN_RANK[b.group.run];
    if (r !== 0) return r;
    if (a.newest !== b.newest) return b.newest - a.newest;
    return a.group.project < b.group.project ? -1 : a.group.project > b.group.project ? 1 : 0;
  });
  return keyed.map((k) => k.group);
}

/** "2 working · 1 idle · 3 completed": the non-zero counts in attention order. */
export function groupSummary(counts: Readonly<Record<RunState, number>>): string {
  const parts: string[] = [];
  for (const s of RUN_STATES) {
    if (counts[s] > 0) parts.push(`${counts[s]} ${s === "ended" ? "completed" : RUN_LABEL[s]}`);
  }
  return parts.join(" \u00b7 ");
}
