// SNOOZE - which live rows are quieted right now, and the rows the attention surfaces read. One shared
// derivation: `useLiveSessions` returns it, and every attention consumer (chip, nav badge, banner, notifications)
// gets the same answer. Evaluated against the clock with a single timer set to the nearest deadline, so a
// snooze wakes by time with no poll.

import { useEffect, useMemo, useState } from "react";
import type { LiveStatusRow } from "../api/sessions";
import { activeSnoozes, snoozeDeadline, type SnoozeEntry } from "../lib/snooze";
import { useSnoozes } from "../lib/snoozeStore";

const NO_SNOOZES: ReadonlyMap<string, SnoozeEntry> = new Map();

export function useSnoozedRows(rows: readonly LiveStatusRow[]): {
  snoozed: ReadonlyMap<string, SnoozeEntry>;
  attentionRows: LiveStatusRow[];
} {
  const entries = useSnoozes();
  const [tick, setTick] = useState(0);
  const snoozed = useMemo(
    () => (entries.length === 0 ? NO_SNOOZES : activeSnoozes(entries, rows, Date.now())),
    // `tick` re-evaluates after a deadline passes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [entries, rows, tick],
  );
  useEffect(() => {
    if (snoozed.size === 0) return;
    let next = Infinity;
    for (const e of snoozed.values()) next = Math.min(next, snoozeDeadline(e));
    const id = setTimeout(() => setTick((t) => t + 1), Math.max(0, next - Date.now()) + 20);
    return () => clearTimeout(id);
  }, [snoozed]);
  const attentionRows = useMemo(
    () => (snoozed.size === 0 ? (rows as LiveStatusRow[]) : rows.filter((r) => !snoozed.has(r.session_id))),
    [rows, snoozed],
  );
  return { snoozed, attentionRows };
}
