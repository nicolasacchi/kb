// The one order of the terminals beside an open one: the column at every width, the desktop list of terminals with
// its numbers, and the keys that step from one to the next all read it here. Pure: rows in, blocks out.
//
// A row moves only when the operator moves it. So nothing here reads which terminal is open, which ones this tab
// holds, who asks, what works, what is pinned or who wrote last: a mark says those, and Alt+N goes to who waits.
//
// The blocks are the named groups and then the projects, both by name; once the operator moved one, all of them stand
// as he left them (`order/blockOrder.ts`). In a block the rows stand as the operator put
// them (`order/ownOrder.ts`); where he moved none, by their start, the oldest first. One that was started again counts
// from the start of the first of its chain, so it has the place of the one before it, and a new one is at the end. A
// daemon that keeps no order says only when each terminal started, and that is the order then.
//
// The Terminals page (`hubGroups.ts`) and the phone's sheet (`switchModel.ts`) have an order of their own where the
// operator made none.

import { byGroupName } from "../groups/groupPlace";
import { blockKey, blockPlaces, byPlace } from "../order/blockOrder";
import { byChain, fixedFirst, sinceOf } from "../order/ownOrder";
import type { HubRow } from "./termHub";

export interface ColumnBlock {
  /** No two blocks share it, also where a group is called like a project. */
  key: string;
  /** The id of the named group; null for a project. */
  named: string | null;
  /** The heading: the name of the group, or the project. */
  name: string;
  /** Live rows only. */
  rows: HubRow[];
}

const inBlock = (a: HubRow, b: HubRow): number => fixedFirst(a, b) || sinceOf(a) - sinceOf(b) || byChain(a, b);

const byBlock = (a: ColumnBlock, b: ColumnBlock): number =>
  Number(a.named === null) - Number(b.named === null) ||
  byGroupName({ id: a.named ?? a.name, name: a.name }, { id: b.named ?? b.name, name: b.name });

export function columnBlocks(rows: readonly HubRow[]): ColumnBlock[] {
  const by = new Map<string, ColumnBlock>();
  for (const r of rows) {
    if (r.run === "ended") continue;
    const key = blockKey(r);
    let b = by.get(key);
    if (b === undefined) {
      b = { key, named: r.placeId, name: r.placeName ?? r.project, rows: [] };
      by.set(key, b);
    }
    // A row kept under its old heading may still say the old name: one that is in the group knows better.
    if (r.placeId !== null && r.group === r.placeId && r.groupName !== null) b.name = r.groupName;
    b.rows.push(r);
  }
  for (const b of by.values()) b.rows.sort(inBlock);
  const places = blockPlaces(rows);
  return [...by.values()].sort((a, b) => byPlace(places, a.key, b.key) || byBlock(a, b));
}

export const columnOrder = (rows: readonly HubRow[]): HubRow[] => columnBlocks(rows).flatMap((b) => b.rows);
