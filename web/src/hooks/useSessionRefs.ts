// CVDATA: files / commits a session touched, for the Conversation view's links.
// Finite-by-event (#23): staleTime Infinity, only fetched while `enabled`.

import { useQuery } from "@tanstack/react-query";
import { fetchSessionCommits, fetchSessionFiles } from "../api/sessions";

export const sessionFilesKey = (sid: string | undefined) => ["sessions", "files", sid] as const;
export const sessionCommitsKey = (sid: string | undefined) => ["sessions", "commits", sid] as const;

export function useSessionFiles(sid: string | undefined, enabled: boolean) {
  return useQuery({
    queryKey: sessionFilesKey(sid),
    enabled: !!sid && enabled,
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchSessionFiles(sid as string, signal),
  });
}

export function useSessionCommits(sid: string | undefined, enabled: boolean) {
  return useQuery({
    queryKey: sessionCommitsKey(sid),
    enabled: !!sid && enabled,
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchSessionCommits(sid as string, signal),
  });
}
