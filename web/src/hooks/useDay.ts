// The days of the Worklog: `["changes", "day", since, until, project]` (`GET /api/changes?detail=day&fold=short`)
// and, for one day and a caller of the terminal tier, `["term", "who-used", "day", since, until]` beside it.
// The SSE bridge reaches the first by its `["changes"]` prefix when a session is saved. What runs now has no
// such event, so both are finite-stale, and days that are not over are read again when the window gets the
// focus.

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

/** `live`: the last day is not over. `project`: only that one, by its id or its name. */
export function useDay({ since, until }: DayWindow, live: boolean, opts: { project?: string; enabled?: boolean } = {}): DayRead {
  const { project, enabled = true } = opts;
  const q = useQuery({
    queryKey: ["changes", "day", since, until, project ?? null] as const,
    queryFn: ({ signal }) => fetchChanges({ since, until, detail: "day", fold: "short", project }, signal),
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

/** `admitted`: one day is shown, and the caller is of the terminal tier. The figures are for nobody else. */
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
