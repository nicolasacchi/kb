// DISP45 — the keys-fallback offers of the Dispatch board. A live row that is blocked on a PERMISSION dialog in a
// kb-term terminal is a candidate; the daemon alone decides whether it gets a card (`GET /api/dispatch/keys-offer`:
// null while a hook request is pending, a key map is missing, or the flag is off). Server state rides TanStack Query
// under the `["dispatch"]` prefix, so the one `dispatch.updated` arm of the SSE bridge re-reads an offer when a hook
// request appears (invariant #23: `staleTime: Infinity`, no polling, no stream of its own). A new dialog of the same
// session is a new key (its block instant), and the live rows themselves re-read on `session.state`.

import { useMemo } from "react";
import { useQueries } from "@tanstack/react-query";
import { fetchKeysOffer, type KeysOffer } from "../api/dispatch";
import type { LiveStatusRow } from "../api/sessions";

export const keysOfferKey = (sessionId: string, since: number) =>
  ["dispatch", "keys-offer", sessionId, since] as const;

/** One card to draw: the daemon's offer plus the live row's own display facts. */
export interface KeysEntry {
  offer: KeysOffer;
  name?: string;
  summary?: string;
  /** The row that asks. */
  row?: LiveStatusRow;
}

/** The live rows that may have a keys offer: blocked on a permission, bound to a terminal, with a block instant. */
export function keysCandidates(rows: readonly LiveStatusRow[], skip: ReadonlySet<string>): LiveStatusRow[] {
  return rows.filter(
    (r) =>
      r.blocked &&
      r.request?.kind === "permission" &&
      r.term !== undefined &&
      r.blocked_since_unix !== undefined &&
      !skip.has(r.session_id),
  );
}

/**
 * The offers for `rows`. `skip` is the sessions that already have a permission card (the hook path wins; the
 * daemon says the same by answering null). `enabled` is false when the operator routes are unusable.
 */
export function useKeysOffers(
  rows: readonly LiveStatusRow[],
  skip: ReadonlySet<string>,
  enabled: boolean,
): KeysEntry[] {
  const cands = useMemo(() => (enabled ? keysCandidates(rows, skip) : []), [rows, skip, enabled]);
  const results = useQueries({
    queries: cands.map((r) => ({
      queryKey: keysOfferKey(r.session_id, r.blocked_since_unix ?? 0),
      queryFn: ({ signal }: { signal: AbortSignal }) => fetchKeysOffer(r.session_id, signal),
      staleTime: Infinity,
    })),
  });
  return useMemo(() => {
    const out: KeysEntry[] = [];
    results.forEach((q, i) => {
      const r = cands[i];
      const data = q.data;
      if (r !== undefined && data !== undefined && data.kind === "ok" && data.data.keys_offer !== null) {
        out.push({ offer: data.data.keys_offer, name: r.name, summary: r.request?.summary, row: r });
      }
    });
    return out;
  }, [results, cands]);
}
