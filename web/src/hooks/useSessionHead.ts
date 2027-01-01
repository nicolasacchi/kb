// One session's own row (`GET /api/sessions/{sid}`) and nothing else, for a
// caller that needs its project or its capture path but none of the nine other
// reads of `useSessionDetail`. The key extends `["session", sid]`, so whatever
// refreshes the full detail refreshes this too (#23).

import { useQuery } from "@tanstack/react-query";
import { fetchSession, type SessionDetail } from "../api/sessions";

export const sessionHeadKey = (sid: string | null) => ["session", sid, "head"] as const;

export function useSessionHead(sid: string | null): {
  detail: SessionDetail | null;
  loading: boolean;
  /** Read it again after an error. */
  retry: () => void;
} {
  const q = useQuery({
    queryKey: sessionHeadKey(sid),
    enabled: !!sid,
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchSession(sid as string, signal),
  });
  return { detail: q.data ?? null, loading: !!sid && q.isPending, retry: () => void q.refetch() };
}
