// The `["term","starts"]` query. No event says that a session started a project's
// row anew, so it has a finite staleTime and no poll: the pages with a New session
// button read it when they open, the launcher again when its answer is older than
// a minute. Held data stays on screen meanwhile. Components never call fetch.

import { useCallback } from "react";
import { useQuery } from "@tanstack/react-query";
import { TermsApiError } from "../../api/terms";
import { TERM_STARTS_KEY, fetchStarts, type TermStarts } from "./startsApi";

export const STARTS_STALE_MS = 60_000;

export interface TermStartsRead {
  data: TermStarts | undefined;
  /** Nothing is held yet and the answer is on its way. */
  loading: boolean;
  /** Nothing is held and the daemon did not answer. A refusal, or no such route, is not a failure: there is nothing to offer. */
  failed: boolean;
  fetching: boolean;
  retry: () => void;
}

export function useTermStarts(): TermStartsRead {
  const { data, error, isPending, isFetching, refetch } = useQuery({
    queryKey: TERM_STARTS_KEY,
    queryFn: ({ signal }) => fetchStarts(signal),
    staleTime: STARTS_STALE_MS,
    // The launcher has a form for the meantime and a button to ask again.
    retry: false,
  });
  const retry = useCallback(() => void refetch(), [refetch]);
  const refused = error instanceof TermsApiError && error.status < 500;
  return {
    data,
    loading: isPending,
    failed: data === undefined && error !== null && !refused,
    fetching: isFetching,
    retry,
  };
}
