// DISP14 — the Dispatch board's server state. The bridge owns freshness
// (invariant #23): `staleTime: Infinity`, no polling, and the one
// `dispatch.updated` arm in `api/queryClient.ts` invalidates the whole
// `["dispatch"]` prefix (and `["sessions", "card"]`, whose `control` lane
// counts the same rows). No hook here subscribes to anything.

import { useCallback, useEffect, useMemo, useState } from "react";
import { useQuery, type QueryClient } from "@tanstack/react-query";
import {
  fetchDispatchList,
  fetchDispatchPolicy,
  fetchDispatchRules,
  type DispatchAct,
  type DispatchPolicy,
  type DispatchRule,
} from "../api/dispatch";
import type { RequestKind } from "../api/generated/RequestKind";
import type { LiveStatusRow } from "../api/sessions";
import { rowRequest } from "../lib/liveRowWire";
import { bannerActs, boardAsk, boardHolds, boardPermission, handOverEnds, mergeActs, pendingCount } from "../lib/dispatchBoard";

export const DISPATCH_KEY = ["dispatch"] as const;
export const DISPATCH_LIST_KEY = ["dispatch", "list"] as const;
export const DISPATCH_PENDING_KEY = ["dispatch", "pending"] as const;
export const DISPATCH_POLICY_KEY = ["dispatch", "policy"] as const;
export const DISPATCH_RULES_KEY = ["dispatch", "rules"] as const;
export const DISPATCH_PROBE_KEY = ["dispatch", "probe"] as const;
export const DISPATCH_OPEN_KEY = ["dispatch", "open"] as const;
export const dispatchSessionKey = (sid: string) => ["dispatch", "session", sid] as const;

/** The probe's query options, shared by `useDispatchEnabled` and the terminal's tolerant twin. */
export const DISPATCH_PROBE_OPTIONS = {
  queryKey: DISPATCH_PROBE_KEY,
  queryFn: ({ signal }: { signal: AbortSignal }) => fetchDispatchList({ limit: 1 }, signal),
  staleTime: Infinity,
};

/**
 * True only when `GET /api/dispatch` answers 200 (dispatch is on and the caller
 * may read it). The sessions page renders its one link from this, so a daemon
 * with `[dispatch]` off shows no link and its DOM does not change. A cheap
 * `limit=1` read; loading and errors read as false.
 */
export function useDispatchEnabled(): boolean {
  const q = useQuery(DISPATCH_PROBE_OPTIONS);
  return q.data?.kind === "ok";
}

export type DispatchStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface DispatchBoardData {
  status: DispatchStatus;
  /** 401 or 403 when `status` is "denied". */
  deniedStatus: number | null;
  /** Nothing could be read at all (`status` is "error"). */
  error: string | null;
  /** A later read failed: the acts shown are the last ones that arrived. */
  refreshError: string | null;
  retry: () => void;
  acts: DispatchAct[];
  policy: DispatchPolicy | null;
  /** True while the newest 200 acts did not reach the oldest one (more exist). */
  truncated: boolean;
}

export function useDispatch(): DispatchBoardData {
  const list = useQuery({
    queryKey: DISPATCH_LIST_KEY,
    queryFn: ({ signal }) => fetchDispatchList({}, signal),
    staleTime: Infinity,
  });
  // The acts waiting on the operator are fetched on their own so an old one is
  // never pushed off the page by newer traffic.
  const pending = useQuery({
    queryKey: DISPATCH_PENDING_KEY,
    queryFn: ({ signal }) => fetchDispatchList({ state: "pending-operator" }, signal),
    staleTime: Infinity,
  });
  const policy = useQuery({
    queryKey: DISPATCH_POLICY_KEY,
    queryFn: ({ signal }) => fetchDispatchPolicy(signal),
    staleTime: Infinity,
  });

  const listData = list.data;
  const pendingData = pending.data;
  const policyData = policy.data;
  const acts = useMemo(
    () =>
      mergeActs(
        listData?.kind === "ok" ? listData.data.items : [],
        pendingData?.kind === "ok" ? pendingData.data.items : [],
      ),
    [listData, pendingData],
  );

  const { refetch: rereadList } = list;
  const { refetch: rereadPending } = pending;
  const { refetch: rereadPolicy } = policy;
  const retry = useCallback(() => {
    void rereadList();
    void rereadPending();
    void rereadPolicy();
  }, [rereadList, rereadPending, rereadPolicy]);

  let status: DispatchStatus = "ready";
  let deniedStatus: number | null = null;
  // An act that waits for the operator must not vanish because one read failed.
  const failed = list.error ?? pending.error;
  if (list.isPending) status = "loading";
  else if (list.error && listData === undefined) status = "error";
  else if (listData?.kind === "off") status = "off";
  else if (listData?.kind === "denied") {
    status = "denied";
    deniedStatus = listData.status;
  }
  return {
    status,
    deniedStatus,
    error: status === "error" ? String(list.error) : null,
    refreshError: status === "ready" && failed ? String(failed) : null,
    retry,
    acts,
    policy: policyData?.kind === "ok" ? policyData.data : null,
    truncated: listData?.kind === "ok" && listData.data.next_cursor !== null,
  };
}

// DISP24 - the control banner and the "controlled" chip. Both ride the one
// shared probe (`useDispatchEnabled`, one request however many callers) and
// their own query is `enabled` only once the probe answered 200, so a daemon
// with `[dispatch]` off sees exactly the probe and nothing else. The
// `["dispatch"]` prefix invalidation covers both keys.

/** The policy read (`paused`, `hands_off`), or null until it is read or when dispatch is off. */
export function useDispatchPolicy(enabled: boolean): DispatchPolicy | null {
  const q = useQuery({
    queryKey: DISPATCH_POLICY_KEY,
    queryFn: ({ signal }) => fetchDispatchPolicy(signal),
    staleTime: Infinity,
    enabled,
  });
  return q.data?.kind === "ok" ? q.data.data : null;
}

/**
 * The acts addressed to `sid` that a banner lists (in flight, newest first).
 * The server's `session=` also matches senders and ancestry, so the result is
 * re-filtered here to the acts whose target IS this session. `nowMs` is the
 * caller's clock: a line leaves by time too, with no event to say so.
 */
export function useSessionActs(sid: string | undefined, enabled: boolean, nowMs: number): DispatchAct[] {
  const q = useQuery({
    queryKey: dispatchSessionKey(sid ?? ""),
    queryFn: ({ signal }) => fetchDispatchList(sid ? { session: sid, limit: 50 } : { limit: 50 }, signal),
    staleTime: Infinity,
    enabled: enabled && Boolean(sid),
  });
  const data = q.data;
  return useMemo(
    () => (sid && data?.kind === "ok" ? bannerActs(data.data.items, sid, nowMs) : []),
    [data, sid, nowMs],
  );
}

/** The acts that are open: ONE read, shared by every row that asks about its session. */
const DISPATCH_OPEN_OPTIONS = {
  queryKey: DISPATCH_OPEN_KEY,
  queryFn: ({ signal }: { signal: AbortSignal }) => fetchDispatchList({ state: "pending-operator,queued" }, signal),
  staleTime: Infinity,
};

/**
 * Whether the Dispatch board answers for session `sid` now (`boardHolds`), so nothing else may offer to. Null
 * while that is not known (the reads are under way, or failed); false where dispatch is off or not readable.
 */
export function useDispatchHolds(sid: string): boolean | null {
  const probe = useQuery(DISPATCH_PROBE_OPTIONS).data;
  const open = useQuery({ ...DISPATCH_OPEN_OPTIONS, enabled: probe?.kind === "ok" }).data;
  const items = open?.kind === "ok" ? open.data.items : undefined;
  // A decision that nobody fetches writes no event: look again when it stops counting.
  const [looks, again] = useState(0);
  useEffect(() => {
    const now = Date.now();
    const ends = (items ?? []).map(handOverEnds).filter((t): t is number => t !== null && t > now);
    if (ends.length === 0) return;
    const timer = setTimeout(() => again((n) => n + 1), Math.min(...ends) - now + 50);
    return () => clearTimeout(timer);
  }, [items, looks]);
  if (probe === undefined) return null;
  if (probe.kind !== "ok") return false;
  return items !== undefined ? boardHolds(items, sid) : null;
}

/** The act on the Dispatch board that asks what session `sid` waits for; null when there is none, or none is known. */
export function useBoardAsk(sid: string, kind?: RequestKind): string | null {
  const probe = useQuery(DISPATCH_PROBE_OPTIONS).data;
  const open = useQuery({ ...DISPATCH_OPEN_OPTIONS, enabled: probe?.kind === "ok" }).data;
  return probe?.kind === "ok" && open?.kind === "ok" ? boardAsk(open.data.items, sid, kind) : null;
}

/**
 * PERMCARD: the request on the Dispatch board that is the permission question of `row`, to be answered there from any
 * page; null when there is none, or none is known. A null `row` asks for no permission.
 */
export function useBoardPermission(row: LiveStatusRow | null): DispatchAct | null {
  const probe = useQuery({ ...DISPATCH_PROBE_OPTIONS, enabled: row !== null }).data;
  const open = useQuery({ ...DISPATCH_OPEN_OPTIONS, enabled: row !== null && probe?.kind === "ok" }).data;
  if (row === null || probe?.kind !== "ok" || open?.kind !== "ok") return null;
  const request = rowRequest(row);
  return boardPermission(open.data.items, { session_id: row.session_id, tool: request?.tool ?? row.blocked_tool, line: request?.summary });
}

/** The same, read again now: what the board showed may have been answered since. */
export async function readBoardAsk(qc: QueryClient, sid: string, kind?: RequestKind): Promise<string | null> {
  const open = await qc.fetchQuery({ ...DISPATCH_OPEN_OPTIONS, staleTime: 0 });
  return open.kind === "ok" ? boardAsk(open.data.items, sid, kind) : null;
}

/**
 * DISP31 - how many acts wait for the operator's tap and can still be
 * released (their five minutes are not up by `nowMs`). The query is the
 * board's own pending read (same key, same fetch), re-read when
 * `dispatch.updated` arrives; the count never rides a stream of its own.
 */
export function usePendingCount(enabled: boolean, nowMs: number): number {
  const q = useQuery({
    queryKey: DISPATCH_PENDING_KEY,
    queryFn: ({ signal }) => fetchDispatchList({ state: "pending-operator" }, signal),
    staleTime: Infinity,
    enabled,
  });
  const data = q.data;
  return useMemo(() => {
    // A page without `items` (a foreign or stubbed answer) counts as nothing, never a throw.
    const items = enabled && data?.kind === "ok" ? data.data.items : undefined;
    return Array.isArray(items) ? pendingCount(items, nowMs) : 0;
  }, [enabled, data, nowMs]);
}

/**
 * DISP43: the operator's standing permission rules. `null` while loading and when the daemon answers a bodiless 404
 * (dispatch or `[dispatch] permission_hook` is off): the board then shows no rules editor. Re-read when
 * `dispatch.updated` arrives (the `["dispatch"]` prefix).
 */
export function useDispatchRules(enabled: boolean): DispatchRule[] | null {
  const q = useQuery({
    queryKey: DISPATCH_RULES_KEY,
    queryFn: ({ signal }) => fetchDispatchRules(signal),
    staleTime: Infinity,
    enabled,
  });
  return q.data?.kind === "ok" ? q.data.data.rules : null;
}
