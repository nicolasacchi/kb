// The `["term","who-used",span,provider]` query. No event tells when a session's tokens are counted
// (a capture lands at the end of a turn), so it is a finite-stale read while the panel is open: one
// minute, no polling, and a Refresh button.

import { useQuery } from "@tanstack/react-query";
import type { UsageBySessionReply } from "../../api/generated/UsageBySessionReply";
import { fetchUsageBySession } from "../../api/usageBySession";
import type { UsageSpan } from "./whoUsedModel";

export const WHO_USED_STALE_MS = 60_000;

export interface WhoUsedRead {
  /** Undefined until the first answer; null when this daemon has none to give. */
  reply: UsageBySessionReply | null | undefined;
  failed: boolean;
  busy: boolean;
  refresh: () => void;
}

export function useUsageBySession(span: UsageSpan, provider: string | null): WhoUsedRead {
  const q = useQuery({
    queryKey: ["term", "who-used", span, provider] as const,
    queryFn: ({ signal }) => fetchUsageBySession(span, provider, signal),
    staleTime: WHO_USED_STALE_MS,
    retry: false,
  });
  return { reply: q.data, failed: q.isError, busy: q.isFetching, refresh: () => void q.refetch() };
}
