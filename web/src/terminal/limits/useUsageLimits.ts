// The `["term","limits"]` query. No event tells when a plan's use changes, so it is a finite-stale
// read: five minutes (the runner asks omp no more often than that), again every five minutes while a
// surface that shows it is mounted and the page is visible, and by the Refresh button. TanStack
// pauses the interval while the page is hidden and `refetchOnWindowFocus` catches up afterwards.

import { useMemo } from "react";
import { queryOptions, useQuery } from "@tanstack/react-query";
import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import { fetchUsageLimits } from "../../api/usageLimits";
import { planProvider } from "../harnessCaps";
import type { StatusChip } from "../statusChips";
import { limitChip, planOf } from "./limitsModel";

export const LIMITS_STALE_MS = 5 * 60_000;

export const usageLimitsOptions = queryOptions({
  queryKey: ["term", "limits"] as const,
  queryFn: ({ signal }) => fetchUsageLimits(signal),
  staleTime: LIMITS_STALE_MS,
  refetchOnWindowFocus: true,
  retry: false,
});

export interface UsageLimits {
  /** Undefined until the first answer; null when this daemon has none to give. */
  reply: UsageLimitsReply | null | undefined;
  /** When `reply` came, in milliseconds. */
  readAt: number;
  failed: boolean;
  busy: boolean;
  refresh: () => void;
}

export function useUsageLimits(opts: { enabled?: boolean; poll?: boolean } = {}): UsageLimits {
  const q = useQuery({
    ...usageLimitsOptions,
    enabled: opts.enabled ?? true,
    // A daemon without the route has nothing to tell the next time either.
    refetchInterval: ({ state }) => (opts.poll === true && state.data !== null ? LIMITS_STALE_MS : false),
  });
  return { reply: q.data, readAt: q.dataUpdatedAt, failed: q.isError, busy: q.isFetching, refresh: () => void q.refetch() };
}

/**
 * The chip of a terminal's header, or null. `reported` is the provider the session's status names.
 * Nothing is read while the plan of the session is not known.
 */
export function useLimitChip(harness: string, reported: string | undefined): StatusChip | null {
  const provider = planProvider(harness, reported);
  const { reply, readAt } = useUsageLimits({ enabled: provider !== null, poll: true });
  return useMemo(() => {
    if (provider === null || !reply) return null;
    const plan = planOf(reply, harness, provider);
    return plan === null ? null : limitChip(plan, Math.floor(readAt / 1000));
  }, [reply, readAt, harness, provider]);
}
