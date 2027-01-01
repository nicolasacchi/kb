// HUBSWITCH — what the left column lists, in its order (`columnOrder.ts`): the live ones in their blocks, the ended ones, and which of them
// this tab holds. In a window of one project or group only its rows (`scope.ts`). Fetches nothing: `useSwitchRows` reads the shared caches.

import { useMemo } from "react";
import { columnBlocks, type ColumnBlock } from "./columnOrder";
import { scopeRows } from "./scope";
import { useScope } from "./scopeHere";
import { OPEN_GROUP_MIN } from "./switchModel";
import type { HubRow } from "./termHub";
import { useHeldIds } from "./useHeldIds";
import { useSwitchRows } from "./useSwitchRows";

export interface SwitchColumn {
  blocks: ColumnBlock[];
  /** Ended rows, newest first. */
  ended: HubRow[];
  /** The terminals this tab holds, each where it stands; empty while there are fewer than two. */
  open: HubRow[];
}

/**
 * `rows`: every terminal, also those of other projects. `inside`: those of this window. `column` keeps its identity
 * until a row, a place, the scope or what this tab holds changes.
 */
export function useSwitchColumn(): { rows: HubRow[]; inside: HubRow[]; column: SwitchColumn } {
  const rows = useSwitchRows();
  const scope = useScope();
  const inside = useMemo(() => scopeRows(rows, scope), [rows, scope]);
  const held = useHeldIds();
  // Apart from what is held: opening a terminal draws no block again.
  const listed = useMemo(() => ({ blocks: columnBlocks(inside), ended: inside.filter((r) => r.run === "ended") }), [inside]);
  const column = useMemo(() => {
    const open = [...listed.blocks.flatMap((b) => b.rows), ...listed.ended].filter((r) => held.includes(r.term.id));
    return { ...listed, open: open.length >= OPEN_GROUP_MIN ? open : [] };
  }, [listed, held]);
  return { rows, inside, column };
}
