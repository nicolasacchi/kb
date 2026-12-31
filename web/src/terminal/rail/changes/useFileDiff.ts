// CHGDIFF — one file's diff as a TanStack query. Key ["term","diff",termId,path];
// a finite staleTime and a short gcTime (a diff is never kept in a long-lived
// cache), `enabled` only while the row is expanded, a manual `refetch` and
// nothing else: no SSE invalidation, no polling, no persistence — the
// documented no-SSE-tie kind of exception (#23).
//
// Review changes names the base and the file's stamp from its list, and both are
// in the key: the text of a stamp never gets old, and a file that was written
// again is read again, with the text it had on screen until the new one is here.

import { keepPreviousData, useQuery, type UseQueryOptions } from "@tanstack/react-query";
import { fetchFileDiff, type ChangesBase, type FileDiff } from "./diffApi";

export const DIFF_STALE_MS = 10_000;
export const DIFF_GC_MS = 30_000;

/** The diff of a file as a list of changes has it. */
export interface ListedDiff {
  base: ChangesBase;
  stamp: string;
  /** The copy it is in; absent for the terminal's own folder. */
  copy?: string;
}

export const diffKey = (termId: string, path: string, listed?: ListedDiff): readonly string[] =>
  listed === undefined ? ["term", "diff", termId, path] : ["term", "diff", termId, path, listed.base, listed.stamp, ...(listed.copy === undefined ? [] : [listed.copy])];

export function fileDiffOptions(termId: string, path: string, open: boolean, listed?: ListedDiff): UseQueryOptions<FileDiff> {
  return {
    queryKey: diffKey(termId, path, listed),
    queryFn: ({ signal }) => fetchFileDiff(termId, path, signal, listed?.base, listed?.copy),
    enabled: open && termId !== "" && path !== "",
    staleTime: listed === undefined ? DIFF_STALE_MS : Infinity,
    ...(listed === undefined ? {} : { placeholderData: keepPreviousData }),
    gcTime: DIFF_GC_MS,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  };
}

export function useFileDiff(termId: string, path: string, open: boolean, listed?: ListedDiff) {
  return useQuery<FileDiff>(fileDiffOptions(termId, path, open, listed));
}
