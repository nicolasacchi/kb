// HUBSWITCH — the switcher's pure stepping, and the grouping of the phone's sheet of terminals ("This project", or
// "This group" when the open terminal stands in a named one, then "Everywhere"). No React, no DOM, no clock: rows in,
// rows or an id out. The order of the column, of the desktop list and of the keys is `columnOrder.ts`; the sheet's
// follows the open terminal and puts who needs you first. The sheet's "Open" (the terminals this browser tab keeps
// alive) has those in an order of the operator's first, then the rest as they were opened. Once he moved a whole
// project or group, each of these lists goes through them in that order (`order/blockOrder.ts`).
//
// "Ended" is the row's run state (`run === "ended"`: the pane died or its
// holder does not answer), the same reading the Terminals page files under
// Completed. HUBCORE keeps `tier === "ended"` exactly in step with it, so
// `needsYouIds` never has one.

import { standsWith } from "../groups/groupPlace";
import { inBlockOrder } from "../order/blockOrder";
import { bySeat } from "../order/openSeats";
import { byOwnOrder, isFixed } from "../order/ownOrder";
import { columnOrder } from "./columnOrder";
import { needsYouIds, type HubRow } from "./termHub";

export const SWITCH_OPEN_KEY = "kb-term-switch-open";

/** Below this many held terminals nothing says which are open: the lists read as if nothing were kept. */
export const OPEN_GROUP_MIN = 2;

export interface SheetGroups {
  /**
   * Live rows that stand with the open terminal: in its named group, else those of its project that are in none.
   */
  thisProject: HubRow[];
  /** Every other live row. */
  everywhere: HubRow[];
}

/** Stable partition: what stands still, then rows needing the operator, relative order kept. */
function needsFirst(rows: HubRow[]): HubRow[] {
  const free = rows.filter((r) => !isFixed(r));
  return [...rows.filter(isFixed), ...free.filter((r) => r.tier === "needs"), ...free.filter((r) => r.tier !== "needs")];
}

/**
 * The rows of the held terminals: the ones in an order of the operator's, then the others in the order of `held`
 * (opening order), where one that was started again keeps its seat. An id with no row is left out.
 */
export function heldRows(rows: readonly HubRow[], held: readonly string[]): HubRow[] {
  const out: HubRow[] = [];
  for (const id of held) {
    const r = rows.find((x) => x.term.id === id);
    if (r !== undefined) out.push(r);
  }
  return inBlockOrder([...out.filter(isFixed).sort(byOwnOrder), ...bySeat(out.filter((r) => !isFixed(r)))], rows);
}

/**
 * The accessible name of the Disconnect control of each open row, by terminal id. A title is not always one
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
 * Split ordered hub rows into the groups of the phone's sheet, ended ones left out. A null `currentProject`
 * (hub page, unknown id) yields no "This project" group. The open terminal
 * stays in its group; the component flags it. `currentGroup` is the named
 * group the open terminal is drawn in: that then takes the place of its project.
 */
export function groupSheet(rows: readonly HubRow[], currentProject: string | null, currentGroup: string | null = null): SheetGroups {
  const live = rows.filter((r) => r.run !== "ended");
  const mine = (r: HubRow): boolean => standsWith(r, currentProject, currentGroup);
  return { thisProject: needsFirst(live.filter(mine)), everywhere: inBlockOrder(needsFirst(live.filter((r) => !mine(r))), rows) };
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
 * `live` walks the column's order (wrapping, ended excluded); `needs` walks the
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
      columnOrder(rows).map((r) => r.term.id),
      currentId,
      dir,
    );
  }
  const ids = needsYouIds(rows);
  if (ids.length === 0) return null;
  if (currentId === null || !ids.includes(currentId)) return ids[0];
  return stepIn(ids, currentId, dir);
}
