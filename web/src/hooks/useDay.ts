// One day for the Day page: `["changes", "day", since, until]` (`GET /api/changes?detail=day`) and, for a
// caller of the terminal tier, `["term", "who-used", "day", since, until]` beside it. The SSE bridge
// reaches the first by its `["changes"]` prefix when a session is saved or a slate moves. What is open or
// waits now has no such event, so both are finite-stale, and a day that is not over is read again when the
// window gets the focus.

import { useQuery } from "@tanstack/react-query";
import { fetchChanges, type ChangesResponse } from "../api/changes";
import type { UsageBySessionReply } from "../api/generated/UsageBySessionReply";
import { fetchUsageOfDay } from "../api/usageBySession";

export const DAY_STALE_MS = 60_000;

export interface DayWindow {
  since: number;
  until: number;
}

export interface DayRead {
  resp: ChangesResponse | undefined;
  failed: boolean;
  busy: boolean;
  /** When `resp` was read, epoch milliseconds. */
  readAt: number;
  refresh: () => void;
}

/** `live`: the day is not over. A day that has not begun is not asked for. */
export function useDay({ since, until }: DayWindow, live: boolean, enabled: boolean): DayRead {
  const q = useQuery({
    queryKey: ["changes", "day", since, until] as const,
    queryFn: ({ signal }) => fetchChanges({ since, until, detail: "day" }, signal),
    staleTime: DAY_STALE_MS,
    refetchOnWindowFocus: live,
    retry: 1,
    enabled,
  });
  return { resp: q.data, failed: q.isError, busy: q.isFetching, readAt: q.dataUpdatedAt, refresh: () => void q.refetch() };
}

export interface DayPlanRead {
  /** Null: this daemon has none to give. */
  reply: UsageBySessionReply | null | undefined;
  failed: boolean;
}

/** `admitted`: the figures of the plan are only for the terminal tier. */
export function useDayPlan({ since, until }: DayWindow, live: boolean, admitted: boolean): DayPlanRead {
  const q = useQuery({
    queryKey: ["term", "who-used", "day", since, until] as const,
    queryFn: ({ signal }) => fetchUsageOfDay(since, until, signal),
    staleTime: DAY_STALE_MS,
    refetchOnWindowFocus: live,
    retry: false,
    enabled: admitted,
  });
  return { reply: q.data, failed: q.isError };
}
