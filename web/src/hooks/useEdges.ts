// The corpus-wide `kind = 'link'` edge list, keyed ["edges", kb] so every
// consumer SHARES one fetch and it is cached across reader→reader navigation
// within a kb (the list is identical for every doc in the corpus). Rides the
// SSE bridge: the docsGate invalidates ["edges", kb] on
// artifact.indexed/removed (links shift on reindex; there is no dedicated
// edge.* event) — invariant #23/#24, no manual EventSource. Corpus-local
// (invariant #29); resolution is unchanged, only fetch/caching lives here.

import { useQuery } from "@tanstack/react-query";
import { fetchAtlasEdges, type AtlasEdge } from "../api/client";

export type UseEdges = {
  edges: AtlasEdge[];
  /** No answer yet: "no links" cannot be said. */
  loading: boolean;
  /** The last request failed and there is no earlier answer. */
  failed: boolean;
  retry: () => void;
};

const NONE: AtlasEdge[] = [];

export function useEdges(kb: string | null): UseEdges {
  const q = useQuery({
    queryKey: ["edges", kb ?? ""],
    enabled: !!kb,
    queryFn: ({ signal }) => fetchAtlasEdges(kb!, signal),
    staleTime: Infinity,
  });
  return {
    edges: q.data ?? NONE,
    loading: q.data === undefined && !q.isError,
    failed: q.data === undefined && q.isError,
    retry: () => void q.refetch(),
  };
}
