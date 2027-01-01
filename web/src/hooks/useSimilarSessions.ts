// Conversations that began as this one did (`GET /api/sessions/recollect` with its first prompt). Asked only when the
// reader opens the section; a capture of the session marks it stale.

import { useQuery } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import { ApiError } from "../api/client";
import type { RecollectResponse } from "../api/generated/RecollectResponse";

/** So many are asked for; the session itself may be one of them. */
const ASKED = 6;
const SHOWN = 5;

export const similarKey = (sid: string) => ["sessions", "knowledge", "similar", sid] as const;

async function fetchSimilar(prompt: string, project: string | undefined, signal?: AbortSignal): Promise<RecollectResponse> {
  const q = new URLSearchParams({ q: prompt, limit: String(ASKED), ...(project ? { project } : {}) });
  const r = await fetch(`${currentDaemonBase()}/api/sessions/recollect?${q.toString()}`, { headers: { Accept: "application/json" }, signal });
  if (!r.ok) throw new ApiError(`recollect: ${r.status}`, r.status);
  return (await r.json()) as RecollectResponse;
}

export function useSimilarSessions(sid: string, prompt: string, project: string | undefined, open: boolean) {
  return useQuery({
    queryKey: similarKey(sid),
    enabled: open && prompt !== "",
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchSimilar(prompt, project, signal),
    select: (d) => d.sessions.filter((s) => s.session_id !== sid).slice(0, SHOWN),
  });
}
