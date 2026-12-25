// A4 — the `kb-session-card/1` read for `/sessions/:sid`. The bridge owns
// freshness (invariant #23): `staleTime: Infinity`, NO `refetchInterval`
// (this is not a new #23 exception). The bridge invalidates it on
// `session.state`, `session.captured`, `slate.updated` and
// `dispatch.updated`, each time only for the cards that event can change
// (see `api/queryClient.ts`).

import { useQuery } from "@tanstack/react-query";
import { fetchSessionCard, type SessionCard } from "../api/sessions";

export const SESSION_CARD_KEY = (sid: string) =>
  ["sessions", "card", sid] as const;

export function useSessionCard(
  sid: string,
  opts?: { enabled?: boolean },
): {
  card: SessionCard | null;
  loading: boolean;
  error: string | null;
  /** Read the card again after an error. */
  retry: () => void;
} {
  const q = useQuery({
    queryKey: SESSION_CARD_KEY(sid),
    queryFn: ({ signal }) => fetchSessionCard(sid, signal),
    staleTime: Infinity,
    // A caller that reaches the hook without a sid (the page calls it
    // before its own `!sid` early return) must not fire
    // `GET /api/sessions//card`.
    enabled: !!sid && (opts?.enabled ?? true),
  });
  return {
    card: q.data ?? null,
    loading: q.isPending,
    error: q.error ? String(q.error) : null,
    retry: () => void q.refetch(),
  };
}
