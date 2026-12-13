// DISP14 — the Dispatch board's server state. The bridge owns freshness
// (invariant #23): `staleTime: Infinity`, no polling, and the one
// `dispatch.updated` arm in `api/queryClient.ts` invalidates the whole
// `["dispatch"]` prefix (and `["sessions", "card"]`, whose `control` lane
// counts the same rows). No hook here subscribes to anything.

import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  fetchDispatchList,
  fetchDispatchPolicy,
  type DispatchAct,
  type DispatchPolicy,
} from "../api/dispatch";
import { mergeActs } from "../lib/dispatchBoard";

export const DISPATCH_KEY = ["dispatch"] as const;
export const DISPATCH_LIST_KEY = ["dispatch", "list"] as const;
export const DISPATCH_PENDING_KEY = ["dispatch", "pending"] as const;
export const DISPATCH_POLICY_KEY = ["dispatch", "policy"] as const;
export const DISPATCH_PROBE_KEY = ["dispatch", "probe"] as const;

/**
 * True only when `GET /api/dispatch` answers 200 (dispatch is on and the caller
 * may read it). The sessions page renders its one link from this, so a daemon
 * with `[dispatch]` off shows no link and its DOM does not change. A cheap
 * `limit=1` read; loading and errors read as false.
 */
export function useDispatchEnabled(): boolean {
  const q = useQuery({
    queryKey: DISPATCH_PROBE_KEY,
    queryFn: ({ signal }) => fetchDispatchList({ limit: 1 }, signal),
    staleTime: Infinity,
  });
  return q.data?.kind === "ok";
}

export type DispatchStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface DispatchBoardData {
  status: DispatchStatus;
  /** 401 or 403 when `status` is "denied". */
  deniedStatus: number | null;
  error: string | null;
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

  let status: DispatchStatus = "ready";
  let deniedStatus: number | null = null;
  if (list.isPending) status = "loading";
  else if (list.error) status = "error";
  else if (listData?.kind === "off") status = "off";
  else if (listData?.kind === "denied") {
    status = "denied";
    deniedStatus = listData.status;
  }
  return {
    status,
    deniedStatus,
    error: list.error ? String(list.error) : null,
    acts,
    policy: policyData?.kind === "ok" ? policyData.data : null,
    truncated: listData?.kind === "ok" && listData.data.next_cursor !== null,
  };
}
