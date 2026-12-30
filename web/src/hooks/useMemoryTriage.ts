import { queryOptions, useQuery } from "@tanstack/react-query";
import { fetchMemoryTriage } from "../api/client";

/** The questions only a person can answer. The rest of the queue is for agents (`kb memory triage`). */
export const ASKED_REASONS = ["flagged", "duplicate", "superseded_not_forgotten"] as const;

/** `GET /api/memory/triage`, for the Memory page. Under `["memories"]`, which the SSE bridge invalidates. */
export const memoryTriageQuery = queryOptions({
  queryKey: ["memories", "triage"],
  queryFn: ({ signal }) => fetchMemoryTriage({ reasons: ASKED_REASONS, limit: 100 }, signal),
});

export function useMemoryTriage(enabled = true) {
  return useQuery({ ...memoryTriageQuery, enabled });
}
