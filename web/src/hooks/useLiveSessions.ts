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
// browser via the SharedWorker; every consumer (the lists of what runs, the
// Header chip) shares this ONE cached query/poll.
//
// Mirrors `useSessionPresence` (useSessions.ts)'s shape — the nearest
// existing #23 exception — but adds the bridge wiring that hook explicitly
// opts out of (presence has no corresponding SSE event to react to;
// `session.state` does).
//
// The rows are read again each time the page gets the focus or is visible again,
// and a question answered on this page is off them at once
// (`lib/answeredHere.ts`).
//
// The answer is shared structurally by `shareLiveRows` (`lib/liveSessionsRead.ts`): the server recomputes
// `since_secs` on every read, so the default sharing would hand every consumer
// a new array every ~10 s although nothing they show changed. A row that
// differs only in `since_secs` keeps its previous object (and so its previous
// `since_secs`): NOTHING may display `since_secs` off these rows. Elapsed time
// is `since_unix` against the client clock (`useNowTick`).

import { useEffect } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../api/sessions";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { readLiveSessions, shareLiveRows } from "../lib/liveSessionsRead";
import { blockedCount } from "../lib/liveSessionLanes";
import { isSnoozed, snoozeDeadline, type SnoozeEntry } from "../lib/snooze";
import { pruneSnoozes } from "../lib/snoozeStore";
import { setAttentionCount } from "./useDocumentTitle";
import { useSnoozedRows } from "./useSnoozedRows";

/// Exported so the bridge (`queryClient.ts`) and any other consumer key off
/// the SAME query key rather than re-typing the literal.
export { LIVE_SESSIONS_KEY, shareLiveRows };

const POLL_MS = 10_000;
const EMPTY: LiveStatusRow[] = [];

// ---- the page comes back ----

/** Focus and visibility come together: one return is one read. */
const SAME_RETURN_MS = 300;
const returns = new Map<QueryClient, { holders: number; off: () => void }>();

/** Read again, whatever the age of the rows, each time the page is in front of a person again. */
function holdReturnReads(qc: QueryClient): () => void {
  const held = returns.get(qc);
  if (held !== undefined) held.holders += 1;
  else {
    let last = -Infinity;
    const read = (): void => {
      if (document.hidden || Date.now() - last < SAME_RETURN_MS) return;
      last = Date.now();
      // A read from before the machine slept may never end: this one takes its place.
      void qc.refetchQueries({ queryKey: LIVE_SESSIONS_KEY, type: "active" });
    };
    window.addEventListener("focus", read);
    document.addEventListener("visibilitychange", read);
    returns.set(qc, {
      holders: 1,
      off: () => {
        window.removeEventListener("focus", read);
        document.removeEventListener("visibilitychange", read);
      },
    });
  }
  return () => {
    const now = returns.get(qc);
    if (now === undefined) return;
    now.holders -= 1;
    if (now.holders > 0) return;
    now.off();
    returns.delete(qc);
  };
}

/// `enabled: false` reads nothing: for a page part that is only for a caller with terminals.
export function useLiveSessions({ enabled = true }: { enabled?: boolean } = {}): {
  rows: LiveStatusRow[];
  loading: boolean;
  /// GLANCE3: the last fetch failed (react-query keeps the previous rows); a list can say so.
  error: boolean;
  /// SNOOZE: sessions the operator snoozed that are still quiet (browser-local; never hides a row from a list).
  snoozed: ReadonlyMap<string, SnoozeEntry>;
  /// SNOOZE: `rows` minus the snoozed ones; what the attention surfaces (chip, badge, banner, toasts) read.
  attentionRows: LiveStatusRow[];
} {
  const qc = useQueryClient();
  useEffect(() => holdReturnReads(qc), [qc]);
  const q = useQuery({
    queryKey: LIVE_SESSIONS_KEY,
    queryFn: ({ signal }) => readLiveSessions(signal),
    enabled,
    staleTime: POLL_MS,
    refetchInterval: POLL_MS,
    // `holdReturnReads` does it, for the window's focus too.
    refetchOnWindowFocus: false,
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
