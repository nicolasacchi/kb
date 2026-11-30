// CHGDIFF — one file's diff as a TanStack query. Key ["term","diff",termId,path];
// a finite staleTime and a short gcTime (a diff is never kept in a long-lived
// cache), `enabled` only while the row is expanded, a manual `refetch` and
// nothing else: no SSE invalidation, no polling, no persistence — the
// documented no-SSE-tie kind of exception (#23).

import { useQuery, type UseQueryOptions } from "@tanstack/react-query";
import { fetchFileDiff, type FileDiff } from "./diffApi";

export const DIFF_STALE_MS = 10_000;
export const DIFF_GC_MS = 30_000;

export const diffKey = (termId: string, path: string) => ["term", "diff", termId, path] as const;

export function fileDiffOptions(termId: string, path: string, open: boolean): UseQueryOptions<FileDiff> {
  return {
    queryKey: diffKey(termId, path),
    queryFn: ({ signal }) => fetchFileDiff(termId, path, signal),
    enabled: open && termId !== "" && path !== "",
    staleTime: DIFF_STALE_MS,
    gcTime: DIFF_GC_MS,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  };
}

export function useFileDiff(termId: string, path: string, open: boolean) {
  return useQuery<FileDiff>(fileDiffOptions(termId, path, open));
}
