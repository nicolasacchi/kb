// HUBSWITCH — the switcher's pure grouping and stepping, shared by the hub's
// switcher column and any other surface that lists terminals "This project" (or
// "This group", when the open terminal stands in a named one) / "Everywhere". No React, no DOM, no clock: rows in, rows or an id out. The
// input is HUBCORE's `orderHub` output; nothing here re-sorts beyond a stable
// "needs you leads" partition inside each group. The one exception is "Open"
// (the terminals this browser tab keeps alive): it is in the order they were
// opened, so a row or a mark there never moves by itself.
//
// "Ended" is the row's run state (`run === "ended"`: the pane died or its
// holder does not answer), the same reading the Terminals page files under
// Completed. HUBCORE keeps `tier === "ended"` exactly in step with it, so the
// ended rows are also the tail of `orderHub` and never among `needsYouIds`.

import { standsWith } from "../groups/groupPlace";
import { needsYouIds, type HubRow } from "./termHub";

export const SWITCH_OPEN_KEY = "kb-term-switch-open";

/** Below this many held terminals there is no "Open" group: the lists read as if nothing were kept. */
export const OPEN_GROUP_MIN = 2;

export interface SwitcherGroups {
  /**
   * The terminals this browser tab holds, in opening order, ended ones included; empty under
   * `OPEN_GROUP_MIN`. A row here is in no other group.
   */
  open: HubRow[];
  /**
   * Live rows that stand with the open terminal: in its named group, else those of its project that are in none.
   */
  thisProject: HubRow[];
  /** Every other live row. */
  everywhere: HubRow[];
  /** Rows whose run state is ended, and only those (never in the two live groups). */
  ended: HubRow[];
}

/** Stable partition: rows needing the operator first, relative order kept. */
function needsFirst(rows: HubRow[]): HubRow[] {
  return [...rows.filter((r) => r.tier === "needs"), ...rows.filter((r) => r.tier !== "needs")];
}

/** The rows of the held terminals, in the order of `held` (opening order). An id with no row is left out. */
export function heldRows(rows: readonly HubRow[], held: readonly string[]): HubRow[] {
  const out: HubRow[] = [];
  for (const id of held) {
    const r = rows.find((x) => x.term.id === id);
    if (r !== undefined) out.push(r);
  }
  return out;
}

/**
 * The accessible name of each Open row's Disconnect control, by terminal id. A title is not always one
 * terminal's ("starting…" is every new one's), so where two rows share it the project is said too, and the
 * terminal's id where the project is the same as well.
 */
export function disconnectNames(open: readonly HubRow[]): ReadonlyMap<string, string> {
  const out = new Map<string, string>();
  for (const r of open) {
    const twins = open.filter((o) => o !== r && o.title === r.title);
    const words = [`Disconnect ${r.title}`];
    if (twins.length > 0 && r.project !== "") words.push(r.project);
    if (twins.some((o) => o.project === r.project)) words.push(r.term.id);
    out.set(r.term.id, words.join(", "));
  }
  return out;
}

/**
 * Split ordered hub rows into the switcher's groups. A null `currentProject`
 * (hub page, unknown id) yields no "This project" group. The open terminal
 * stays in its group; the component flags it. `held` is the ids of the
 * terminals this tab keeps alive, in opening order. `currentGroup` is the named
 * group the open terminal is drawn in: that then takes the place of its project.
 */
export function groupSwitcher(
  rows: readonly HubRow[],
  currentProject: string | null,
  held: readonly string[] = [],
  currentGroup: string | null = null,
): SwitcherGroups {
  const kept = heldRows(rows, held);
  const open = kept.length >= OPEN_GROUP_MIN ? kept : [];
  const thisProject: HubRow[] = [];
  const everywhere: HubRow[] = [];
  const ended: HubRow[] = [];
  for (const r of rows) {
    if (open.includes(r)) continue;
    if (r.run === "ended") ended.push(r);
    else if (standsWith(r, currentProject, currentGroup)) thisProject.push(r);
    else everywhere.push(r);
  }
  return { open, thisProject: needsFirst(thisProject), everywhere: needsFirst(everywhere), ended };
}

/**
 * The order the keys walk: this group or project, then everywhere; ended excluded. It does not look at which terminals
 * are held, so a step never changes what the next step means (the open ones have keys of their own).
 */
export function flattenSwitcher(rows: readonly HubRow[], currentId: string | null): HubRow[] {
  const cur = currentId === null ? undefined : rows.find((r) => r.term.id === currentId);
  const g = groupSwitcher(rows, cur?.project ?? null, [], cur?.placeId ?? null);
  return [...g.thisProject, ...g.everywhere];
}

function stepIn(ids: readonly string[], currentId: string | null, dir: 1 | -1): string | null {
  if (ids.length === 0) return null;
  const i = currentId === null ? -1 : ids.indexOf(currentId);
  if (i === -1) return dir === 1 ? ids[0] : ids[ids.length - 1];
  if (ids.length === 1) return null;
  return ids[(i + dir + ids.length) % ids.length];
}

/**
 * The id one step from `currentId`, or null when there is nowhere to go.
 * `live` walks the display order (wrapping, ended excluded); `needs` walks the
 * needs-you rows oldest block first (wrapping) and from a row that does not
 * need you jumps to the first of them. An ended row is in neither walk.
 */
export function stepTerm(
  rows: readonly HubRow[],
  currentId: string | null,
  dir: 1 | -1,
  mode: "live" | "needs",
): string | null {
  if (mode === "live") {
    return stepIn(
      flattenSwitcher(rows, currentId).map((r) => r.term.id),
      currentId,
      dir,
    );
  }
  const ids = needsYouIds(rows);
  if (ids.length === 0) return null;
  if (currentId === null || !ids.includes(currentId)) return ids[0];
  return stepIn(ids, currentId, dir);
}
