// PH2-CSHELL — the phone menu and the NavSheet's Inbox cell carry an
// attention mark when the unified inbox has something for you. This reads the
// SAME cache entry `useUnifiedInbox` fills (Home and Inbox fetch it) and never
// fetches itself (`enabled: false`): no new request, no poll, no stream
// (invariants #23/#24). Until Home or Inbox has loaded it, the answer is
// `null` ("unknown"), which draws nothing, never a guessed zero.

import { useQuery } from "@tanstack/react-query";
import { fetchUnifiedInbox } from "../api/client";
import { computeInboxBadge } from "../lib/unifiedInbox";
import { unifiedInboxKey } from "./useUnifiedInbox";

export function useInboxAttention(): number | null {
  const q = useQuery({
    queryKey: unifiedInboxKey(),
    queryFn: fetchUnifiedInbox,
    enabled: false,
  });
  const data = q.data;
  return data
    ? computeInboxBadge({ reviews: data.reviews, annotations: data.annotations, kb: data.kb })
    : null;
}
