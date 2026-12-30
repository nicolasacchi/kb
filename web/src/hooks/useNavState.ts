import { useCallback, useContext, useEffect, useMemo, useSyncExternalStore } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { useIdentity } from "./useArtifactHost";
import {
  NAV_ITEMS,
  resolveNavItems,
  type NavState,
  type ResolvedNavItem,
} from "../lib/navItems";
import type { TermRow } from "../api/terms";
import { termAsks } from "../terminal/asks";
import { termsQueryOptions } from "../terminal/useTerms";
import type { LiveStatusRow } from "../api/sessions";
import { LIVE_SESSIONS_KEY } from "./useLiveSessions";
import { useSnoozedRows } from "./useSnoozedRows";
import { blockedElsewhereCount } from "../terminal/hub/elsewhere";
import { isSafeMode } from "../lib/safeMode";

const NO_LIVE: LiveStatusRow[] = [];

/// Terminals that need the operator: blocked rows that are still alive. A stale row (its holder does
/// not answer) is ended like a dead pane, as in the switcher's needs count (`joinHub`).
/// Where a session has a live row, that row says whether it asks (`terminal/asks.ts`), as in the hub.
/// SNOOZE: a terminal whose bound session is snoozed does not count until it wakes.
export function blockedTermCount(
  rows: readonly TermRow[] | undefined,
  snoozedSids?: ReadonlyMap<string, unknown>,
  live: readonly LiveStatusRow[] = NO_LIVE,
): number {
  if (!rows) return 0;
  const bySid = new Map(live.map((l) => [l.session_id, l]));
  let n = 0;
  for (const r of rows) {
    if (termAsks(r, r.session_id ? bySid.get(r.session_id) : null) && !r.pane_dead && !r.stale && r.ended === undefined && !(r.session_id && snoozedSids?.has(r.session_id))) n += 1;
  }
  return n;
}

// Terminals is the FIRST door, so a door that appears only when `/api/identity` has answered would move all the others.
// Until it has, the menu is drawn as it was the last time in this browser.
const TERMINAL_DOOR_KEY = "kb:nav.terminals";

function rememberedTerminalDoor(): boolean {
  try {
    return localStorage.getItem(TERMINAL_DOOR_KEY) === "1";
  } catch {
    return false;
  }
}

// Nav surfaces (and their tests) may render without a QueryClientProvider, and
// hooks cannot be conditional. With no provider the query is DISABLED and runs
// against this private client, which never fetches and holds nothing.
const FALLBACK_CLIENT = new QueryClient();

// The client state nav `badge` / `visible` predicates read. `blockedTerms`
// counts blocked rows of the shared `["terms"]` query (same options as
// `useTerms`, no polling; the SSE bridge keeps it fresh); it only runs for a
// terminal-admitted caller.
// ELSEWHERE: with them the blocked sessions that run in no terminal of kb, which the Terminals page lists as well. A
// session on a terminal's row is not one of these, so none counts twice.
export function useNavState(): NavState {
  const identity = useIdentity();
  const terminalAdmitted = identity?.terminal_admitted === true;
  // What the menu shows. Nothing is asked of the daemon on the strength of it: the query below waits for the answer.
  const doorShown = identity ? terminalAdmitted : rememberedTerminalDoor();
  useEffect(() => {
    if (!identity) return;
    try {
      localStorage.setItem(TERMINAL_DOOR_KEY, terminalAdmitted ? "1" : "0");
    } catch {
      // No storage: the door comes with the answer.
    }
  }, [identity, terminalAdmitted]);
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
      select: (rows) => blockedTermCount(rows, snoozed, liveRows) + blockedElsewhereCount(liveRows ?? NO_LIVE, rows, snoozed),
    },
    client,
  );
  const blockedTerms = terminalAdmitted ? (q.data ?? 0) : 0;
  return useMemo(
    () => ({ terminalAdmitted: doorShown, blockedTerms }),
    [doorShown, blockedTerms],
  );
}

/// NAV_ITEMS resolved against the live nav state.
export function useNavItems(): ResolvedNavItem[] {
  const state = useNavState();
  return useMemo(() => resolveNavItems(NAV_ITEMS, state), [state]);
}
