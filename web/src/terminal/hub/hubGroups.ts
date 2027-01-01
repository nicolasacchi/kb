// TERMUI — the Terminals page's grouping model: one group per named group of
// terminals, then one per project, its completed terminals inside it. Pure: no
// React, no DOM, no clock. The input is the filtered, `orderHub`-ordered row
// list; a project keeps that order in both of its lists and only decides which
// project comes first. The named groups stand first, by name, and their running
// rows by age: neither moves when a state changes. Once the operator moved a
// heading, all of them stand as he left them (`order/blockOrder.ts`).

import { byGroupName, orderInGroup } from "../groups/groupPlace";
import { blockKey, blockPlaces, byPlace } from "../order/blockOrder";
import { sinceOf } from "../order/ownOrder";
import { isEndedRow } from "./hubActions";
import { RUN_LABEL, RUN_STATES, countRuns, worstRun, type RunState } from "./runState";
import type { HubRow } from "./termHub";

export interface HubGroup {
  /** No two headings share it, also where a named group is called like a project. */
  key: string;
  /** The id of the named group; null for a project. */
  named: string | null;
  /** The heading: the rows' shared `project`, or the name of the group. */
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

const RUN_RANK = Object.fromEntries(RUN_STATES.map((s, i) => [s, i])) as Record<RunState, number>;

interface Building {
  named: string | null;
  name: string;
  live: HubRow[];
  ended: HubRow[];
  newest: number;
}

/**
 * In the operator's own order of the headings, when there is one. Else named groups by their name, then projects. Order of these: the project whose `run` is most urgent first
 * (needs you, working, ... only completed last), then the one with the newest
 * terminal, then by project name.
 */
export function groupHub(rows: readonly HubRow[]): HubGroup[] {
  const by = new Map<string, Building>();
  for (const row of rows) {
    const key = blockKey(row);
    let b = by.get(key);
    if (b === undefined) {
      b = { named: row.placeId, name: row.placeName ?? row.project, live: [], ended: [], newest: Number.NEGATIVE_INFINITY };
      by.set(key, b);
    }
    // A row kept under its old heading may still say the old name: one that is in the group knows better.
    if (row.placeId !== null && row.group === row.placeId && row.groupName !== null) b.name = row.groupName;
    (isEndedRow(row) ? b.ended : b.live).push(row);
    // One that was started again makes its project no newer.
    if (sinceOf(row) > b.newest) b.newest = sinceOf(row);
  }
  const keyed: { group: HubGroup; newest: number }[] = [];
  for (const [key, b] of by) {
    const runs = b.live.map((r) => r.run);
    const counts = countRuns(runs);
    counts.ended = b.ended.length;
    keyed.push({
      group: {
        key,
        named: b.named,
        project: b.name,
        live: b.named === null ? b.live : orderInGroup(b.live),
        ended: b.ended,
        run: worstRun(runs) ?? "ended",
        counts,
      },
      newest: b.newest,
    });
  }
  const places = blockPlaces(rows);
  keyed.sort((a, b) => {
    const own = byPlace(places, a.group.key, b.group.key);
    if (own !== 0) return own;
    if (a.group.named !== null || b.group.named !== null) {
      if (a.group.named === null) return 1;
      if (b.group.named === null) return -1;
      return byGroupName({ id: a.group.named, name: a.group.project }, { id: b.group.named, name: b.group.project });
    }
    const r = RUN_RANK[a.group.run] - RUN_RANK[b.group.run];
    if (r !== 0) return r;
    if (a.newest !== b.newest) return b.newest - a.newest;
    return a.group.project < b.group.project ? -1 : a.group.project > b.group.project ? 1 : 0;
  });
  return keyed.map((k) => k.group);
}

/** "2 working · 1 idle · 3 ended": the non-zero counts in attention order. */
export function groupSummary(counts: Readonly<Record<RunState, number>>): string {
  const parts: string[] = [];
  for (const s of RUN_STATES) {
    if (counts[s] > 0) parts.push(`${counts[s]} ${RUN_LABEL[s]}`);
  }
  return parts.join(" \u00b7 ");
}
