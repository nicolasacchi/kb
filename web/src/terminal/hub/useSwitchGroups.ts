// HUBSWITCH — the switcher column's rows in its display groups ("Open", the
// terminals this tab keeps alive; "This project" by the open terminal's
// project, or "This group" when it stands in a named one; "Everywhere"; ended), shared by the open list
// and the mini rail so both show the same terminals in the same order. Fetches
// nothing: `useSwitchRows` reads the shared caches.

import { useMemo } from "react";
import { hereLabel } from "../groups/groupPlace";
import type { HubRow } from "./termHub";
import { groupSwitcher, type SwitcherGroups } from "./switchModel";
import { useHeldIds } from "./useHeldIds";
import { useSwitchRows } from "./useSwitchRows";

export function useSwitchGroups(currentId: string | null): {
  rows: HubRow[];
  groups: SwitcherGroups;
  /** The heading over the open terminal's own. */
  here: string;
} {
  const rows = useSwitchRows();
  const held = useHeldIds();
  const current = currentId === null ? undefined : rows.find((r) => r.term.id === currentId);
  const project = current?.project ?? null;
  const group = current?.placeId ?? null;
  const groups = useMemo(() => groupSwitcher(rows, project, held, group), [rows, project, held, group]);
  return { rows, groups, here: hereLabel(group) };
}
