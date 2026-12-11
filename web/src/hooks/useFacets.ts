import { useQuery } from "@tanstack/react-query";
import { fetchFacets, type FacetBucket } from "../api/client";

const EMPTY: FacetBucket[] = [];

// DK-LIB-A — the kb-category buckets of a kb (the Library rail's Category section). Keyed ["facets", kb] with the
// SAME cache entry (the whole `/facets` response) `useFacetCounts` and the zero-hit recovery read; the SSE bridge
// invalidates it (#23). `select` only narrows what this caller sees.
export function useFacets(kb: string | null | undefined): FacetBucket[] {
  const q = useQuery({
    queryKey: ["facets", kb] as const,
    enabled: !!kb,
    queryFn: ({ signal }) => fetchFacets(kb as string, signal),
    staleTime: Infinity,
    select: (r) => r.categories,
  });
  return q.data ?? EMPTY;
}
