// Track V — an artifact's version timeline (TanStack Query, keyed
// ["versions", kb, id]). The Versions tab and the timeline of the Sessions tab
// share one fetch, and the SSE bridge refreshes it on `artifact.indexed` (there
// is no version.* event).

import { useQuery } from "@tanstack/react-query";
import { fetchVersions, type Version } from "../api/versions";

export type UseVersions = {
  versions: Version[];
  mode: string;
  loading: boolean;
  error: string | null;
  /// Ask again after an error.
  refetch: () => void;
};

export function useVersions(
  kb: string,
  id: string,
  enabled: boolean,
): UseVersions {
  const q = useQuery({
    queryKey: ["versions", kb, id],
    enabled: enabled && !!kb && !!id,
    queryFn: ({ signal }) => fetchVersions(kb, id, signal),
    staleTime: Infinity,
  });
  return {
    versions: q.data?.versions ?? [],
    mode: q.data?.mode ?? "",
    loading: q.isLoading,
    error: q.error
      ? q.error instanceof Error
        ? q.error.message
        : String(q.error)
      : null,
    refetch: () => void q.refetch(),
  };
}
