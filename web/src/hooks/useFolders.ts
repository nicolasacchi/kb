import { useQuery } from "@tanstack/react-query";
import { fetchFolders, type FolderNode } from "../api/client";

const EMPTY: FolderNode[] = [];

// DK-LIB-A — the folder tree of a kb (the Library rail's Folders section). Keyed ["folders", kb] with the SAME
// cache entry (the whole `/folders` response) the move-artifact dialog, the reader and `useFacetCounts` read, so
// they share one fetch; the SSE bridge (queryClient.ts docsGate) invalidates it on index churn, so the hook
// carries no subscribe or refetch plumbing (#23). `select` only narrows what this caller sees.
export function useFolders(kb: string | null | undefined): FolderNode[] {
  const q = useQuery({
    queryKey: ["folders", kb] as const,
    enabled: !!kb,
    queryFn: ({ signal }) => fetchFolders(kb as string, signal),
    staleTime: Infinity,
    select: (r) => r.folders,
  });
  return q.data ?? EMPTY;
}
