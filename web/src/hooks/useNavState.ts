import { useCallback, useContext, useMemo, useSyncExternalStore } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { useIdentity } from "./useArtifactHost";
import {
  NAV_ITEMS,
  resolveNavItems,
  type NavState,
  type ResolvedNavItem,
} from "../lib/navItems";
import type { TermRow } from "../api/terms";
import { termsQueryOptions } from "../terminal/useTerms";
import type { LiveStatusRow } from "../api/sessions";
import { LIVE_SESSIONS_KEY } from "./useLiveSessions";
import { useSnoozedRows } from "./useSnoozedRows";
import { isSafeMode } from "../lib/safeMode";

const NO_LIVE: LiveStatusRow[] = [];

/// Terminals that need the operator: blocked rows that are still alive. A stale row (its holder does
/// not answer) is ended like a dead pane, as in the switcher's needs count (`joinHub`).
/// SNOOZE: a terminal whose bound session is snoozed does not count until it wakes.
export function blockedTermCount(
  rows: readonly TermRow[] | undefined,
  snoozedSids?: ReadonlyMap<string, unknown>,
): number {
  if (!rows) return 0;
  let n = 0;
  for (const r of rows) {
    if (r.blocked === true && !r.pane_dead && !r.stale && r.ended === undefined && !(r.session_id && snoozedSids?.has(r.session_id))) n += 1;
  }
  return n;
}

// Nav surfaces (and their tests) may render without a QueryClientProvider, and
// hooks cannot be conditional. With no provider the query is DISABLED and runs
// against this private client, which never fetches and holds nothing.
const FALLBACK_CLIENT = new QueryClient();

// The client state nav `badge` / `visible` predicates read. `blockedTerms`
// counts blocked rows of the shared `["terms"]` query (same options as
// `useTerms`, no polling; the SSE bridge keeps it fresh); it only runs for a
// terminal-admitted caller.
export function useNavState(): NavState {
  const terminalAdmitted = useIdentity()?.terminal_admitted === true;
  const provided = useContext(QueryClientContext);
  // SNOOZE: a read-only view of the shared live-status cache (no observer, so it can never fetch or touch the
  // query's options; the header chip's `useLiveSessions` owns the poll), so the Terminals door honours the
  // same snoozes as every other badge.
  const client = provided ?? FALLBACK_CLIENT;
  const subscribeLive = useCallback((cb: () => void) => client.getQueryCache().subscribe(cb), [client]);
  const liveRows = useSyncExternalStore(
    subscribeLive,
    () => client.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY),
    () => undefined,
  );
  const { snoozed } = useSnoozedRows(liveRows ?? NO_LIVE);
  const q = useQuery(
    {
      ...termsQueryOptions,
      // BPH-A1: safe mode stops the terminal attention poll (the badge reads 0).
      enabled: terminalAdmitted && provided !== undefined && !isSafeMode(),
      select: (rows) => blockedTermCount(rows, snoozed),
    },
    client,
  );
  const blockedTerms = terminalAdmitted ? (q.data ?? 0) : 0;
  return useMemo(
    () => ({ terminalAdmitted, blockedTerms }),
    [terminalAdmitted, blockedTerms],
  );
}

/// NAV_ITEMS resolved against the live nav state.
export function useNavItems(): ResolvedNavItem[] {
  const state = useNavState();
  return useMemo(() => resolveNavItems(NAV_ITEMS, state), [state]);
}
