// RAILNOW — the Now tab's badge: 1 only while the bound session is blocked on
// the operator. Reads the shared live-status query (no second poll).

import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../../hooks/useSnoozedRows";
import { useTermRail } from "../context";
import { nowBadge } from "./nowModel";

export function useNowBadge(): number | undefined {
  const { sid, presumed } = useTermRail();
  // SNOOZE: a snoozed session shows no badge until it wakes.
  const { attentionRows } = useSnoozedRows(useLiveSessions().rows);
  // A guessed session's "blocked" is never a badge.
  if (!sid || presumed) return undefined;
  return nowBadge(attentionRows.find((r) => r.session_id === sid));
}
