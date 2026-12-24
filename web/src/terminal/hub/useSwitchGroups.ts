// HUBSWITCH — the switcher column's rows in its display groups ("Open", the
// terminals this tab keeps alive; "This project" by the open terminal's
// project; "Everywhere"; ended), shared by the open list
// and the mini rail so both show the same terminals in the same order. Fetches
// nothing: `useSwitchRows` reads the shared caches.

import { useMemo } from "react";
import type { HubRow } from "./termHub";
import { groupSwitcher, type SwitcherGroups } from "./switchModel";
import { useHeldIds } from "./useHeldIds";
import { useSwitchRows } from "./useSwitchRows";

export function useSwitchGroups(currentId: string | null): { rows: HubRow[]; groups: SwitcherGroups } {
  const rows = useSwitchRows();
  const held = useHeldIds();
  const currentProject = useMemo(
    () => (currentId === null ? null : (rows.find((r) => r.term.id === currentId)?.project ?? null)),
    [rows, currentId],
  );
  const groups = useMemo(() => groupSwitcher(rows, currentProject, held), [rows, currentProject, held]);
  return { rows, groups };
}
