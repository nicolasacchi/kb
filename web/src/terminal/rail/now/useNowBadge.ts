// RAILNOW — the Now tab's badge: 1 while the bound session is blocked on the operator, and one for each question that
// waits for him on the project's board (NOW2). A session that does both counts once. Reads the shared live-status and
// board queries (no second poll).

import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../../hooks/useSnoozedRows";
import { useTermRail } from "../context";
import { badgeCount } from "./boardLine";
import { nowBadge } from "./nowModel";
import { useNowBoard } from "./useNowBoard";

export function useNowBadge(): number | undefined {
  const { sid, presumed } = useTermRail();
  // SNOOZE: a snoozed session shows no badge until it wakes.
  const { attentionRows } = useSnoozedRows(useLiveSessions().rows);
  const { waits } = useNowBoard();
  // A guessed session's "blocked" is never a badge; the questions of the board are not a guess.
  const verified = presumed ? undefined : sid;
  const asks = verified !== undefined && nowBadge(attentionRows.find((r) => r.session_id === verified)) !== undefined;
  const n = badgeCount(waits, verified, asks);
  return n > 0 ? n : undefined;
}
