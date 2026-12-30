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
// sharpens the view immediately rather than waiting out the poll (a line an agent
// told the operator, `told`, comes with the same kind). This hook
// opens NO stream of its own — invariant #24, one SSE connection per
// browser via the SharedWorker; every consumer (the /sessions Now band, the
// Header chip) shares this ONE cached query/poll.
//
// Mirrors `useSessionPresence` (useSessions.ts)'s shape — the nearest
// existing #23 exception — but adds the bridge wiring that hook explicitly
// opts out of (presence has no corresponding SSE event to react to;
// `session.state` does).
//
// The answer is shared structurally by `shareLiveRows`: the server recomputes
// `since_secs` on every read, so the default sharing would hand every consumer
// a new array every ~10 s although nothing they show changed. A row that
// differs only in `since_secs` keeps its previous object (and so its previous
// `since_secs`): NOTHING may display `since_secs` off these rows. Elapsed time
// is `since_unix` against the client clock (`useNowTick`).

import { useEffect } from "react";
import { replaceEqualDeep, useQuery } from "@tanstack/react-query";
import { fetchLiveStatus, type LiveStatusRow } from "../api/sessions";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { blockedCount } from "../lib/liveSessionLanes";
import { isSnoozed, snoozeDeadline, type SnoozeEntry } from "../lib/snooze";
import { pruneSnoozes } from "../lib/snoozeStore";
import { setAttentionCount } from "./useDocumentTitle";
import { useSnoozedRows } from "./useSnoozedRows";

/// Exported so the bridge (`queryClient.ts`) and any other consumer key off
/// the SAME query key rather than re-typing the literal.
export { LIVE_SESSIONS_KEY };

const POLL_MS = 10_000;
const EMPTY: LiveStatusRow[] = [];

/** `b` is `a` passed through `replaceEqualDeep`, so equal values are identical: true when only `since_secs` differs. */
function onlyElapsedMoved(a: LiveStatusRow, b: LiveStatusRow): boolean {
  const ra: Record<string, unknown> = a;
  const rb: Record<string, unknown> = b;
  for (const k in rb) if (k !== "since_secs" && rb[k] !== ra[k]) return false;
  for (const k in ra) if (k !== "since_secs" && !(k in rb)) return false;
  return true;
}

/**
 * The query's structural sharing. A row (matched by `session_id`) whose every
 * field but `since_secs` is deep-equal to the previous answer's is the previous
 * OBJECT; when every row is reused in the same order the result is the previous
 * ARRAY, so an unchanged poll re-renders no subscriber. A changed row still
 * shares its unchanged nested values.
 */
export function shareLiveRows(prev: LiveStatusRow[] | undefined, next: LiveStatusRow[]): LiveStatusRow[] {
  if (prev === undefined) return next;
  let bySid: Map<string, LiveStatusRow> | null = null;
  let same = prev.length === next.length;
  const out = next.map((row, i) => {
    let was: LiveStatusRow | undefined = prev[i];
    if (was?.session_id !== row.session_id) {
      // Out of place: find it by id (built once, only for an answer that moved).
      bySid ??= new Map(prev.map((r): [string, LiveStatusRow] => [r.session_id, r]));
      was = bySid.get(row.session_id);
    }
    let keep = row;
    if (was !== undefined) {
      const merged = replaceEqualDeep(was, row);
      keep = merged === was || onlyElapsedMoved(was, merged) ? was : merged;
    }
    if (keep !== prev[i]) same = false;
    return keep;
  });
  return same ? prev : out;
}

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
    structuralSharing: (prev, next) => shareLiveRows(prev as LiveStatusRow[] | undefined, next as LiveStatusRow[]),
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
