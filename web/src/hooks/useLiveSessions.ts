// LSC-4 — the live-sessions cockpit read hook: `GET /api/sessions/live-status`
// (LSC-2's cross-harness beat registry + Tier-0 capture-derived merge).
//
// Invariant #23's FIFTH documented exception (see queryClient.ts's ledger
// comment for the full rationale — this hook is named there too): a finite
// staleTime + a matching ~10s refetchInterval, because elapsed timers are a
// CLIENT concern (`useNowTick` ticks the "Xm ago" labels off `since_unix`;
// re-polling faster buys nothing) PLUS a targeted invalidation on the
// `session.state` SSE kind, wired through the EXISTING bridge
// (`queryClient.ts`'s `startSseInvalidationBridge`) so a real transition
// sharpens the view immediately rather than waiting out the poll. This hook
// opens NO stream of its own — invariant #24, one SSE connection per
// browser via the SharedWorker; every consumer (the /sessions Now band, the
// Header chip) shares this ONE cached query/poll.
//
// Mirrors `useSessionPresence` (useSessions.ts)'s shape — the nearest
// existing #23 exception — but adds the bridge wiring that hook explicitly
// opts out of (presence has no corresponding SSE event to react to;
// `session.state` does).

import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchLiveStatus, type LiveStatusRow } from "../api/sessions";
import { blockedCount } from "../lib/liveSessionLanes";
import { isSnoozed, snoozeDeadline, type SnoozeEntry } from "../lib/snooze";
import { pruneSnoozes } from "../lib/snoozeStore";
import { setAttentionCount } from "./useDocumentTitle";
import { useSnoozedRows } from "./useSnoozedRows";

/// Exported so the bridge (`queryClient.ts`) and any other consumer key off
/// the SAME query key rather than re-typing the literal.
export const LIVE_SESSIONS_KEY = ["sessions", "live"] as const;

const POLL_MS = 10_000;
const EMPTY: LiveStatusRow[] = [];

export function useLiveSessions(): {
  rows: LiveStatusRow[];
  loading: boolean;
  /// GLANCE3: the last fetch failed (react-query keeps the previous rows); the Now band says so.
  error: boolean;
  /// SNOOZE: sessions the operator snoozed that are still quiet (browser-local; never hides a row from a list).
  snoozed: ReadonlyMap<string, SnoozeEntry>;
  /// SNOOZE: `rows` minus the snoozed ones; what the attention surfaces (chip, badge, banner, toasts) read.
  attentionRows: LiveStatusRow[];
} {
  const q = useQuery({
    queryKey: LIVE_SESSIONS_KEY,
    queryFn: ({ signal }) => fetchLiveStatus(signal),
    staleTime: POLL_MS,
    refetchInterval: POLL_MS,
  });
  const rows = q.data ?? EMPTY;
  // FUTERMATTN: the blocked count rides this ONE cached query into the tab
  // title and the app badge (the Header chip always mounts a consumer); no
  // second poll, no stream. Idempotent across consumers.
  const { snoozed, attentionRows } = useSnoozedRows(rows);
  const blocked = blockedCount(attentionRows);
  useEffect(() => {
    if (q.isPending) return;
    setAttentionCount(blocked);
  }, [blocked, q.isPending]);
  // SNOOZE: a snooze that stopped applying (deadline passed, or the view changed) is dropped for good, so
  // the same state coming back later does not re-snooze. An absent row is dropped only when the answer was
  // a non-empty one (an empty or failed answer cannot say the row is gone).
  const settled = !q.isPending && !q.isError;
  useEffect(() => {
    if (!settled) return;
    const bySid = new Map(rows.map((r) => [r.session_id, r]));
    const now = Date.now();
    pruneSnoozes((e) => {
      if (now >= snoozeDeadline(e)) return false;
      const row = bySid.get(e.sid);
      return row === undefined ? rows.length === 0 : isSnoozed(e, row, now);
    });
  }, [settled, rows, snoozed]);
  return { rows, loading: q.isPending, error: q.isError, snoozed, attentionRows };
}
