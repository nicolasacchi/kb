// T14 — the `["terms"]` query: one finite-staleTime read of the
// terminal list. Ledger entry in `web/src/api/queryClient.ts` (the
// next documented #23 exception: 15 s staleTime plus direct
// invalidation on `term.created|term.ended|term.state`, which fire
// only on a lifecycle/state CHANGE, plus one refetch when the tab becomes
// visible again and one debounced invalidation per grid-change frame the
// open panel sees). The query never polls.
import { queryOptions, useQuery } from "@tanstack/react-query";
import { listTerms, type TermRow } from "../api/terms";

/// The ONE definition of the `["terms"]` query, shared by `useTerms` and the
/// nav state's blocked count (HUBDOOR) so the two never drift.
export const termsQueryOptions = queryOptions({
  queryKey: ["terms"] as const,
  queryFn: ({ signal }) => listTerms(signal),
  staleTime: 15_000,
  // A grid owner can change while this tab was hidden (another tab, a local
  // attach): one refetch when the tab is visible again, only if the row is
  // older than staleTime. Not polling; the global default is off.
  refetchOnWindowFocus: true,
});

/// One empty list for every "no data yet" read, so memoised joins keyed on the
/// list's identity do not recompute on each render while the query is pending.
const NO_TERMS: TermRow[] = [];

export function useTerms(): {
  terms: TermRow[];
  isLoading: boolean;
  /// The last read failed. `terms` keeps whatever an earlier read returned (or
  /// is empty): callers must not treat an error as "no such terminal".
  isError: boolean;
} {
  const q = useQuery(termsQueryOptions);
  return { terms: q.data ?? NO_TERMS, isLoading: q.isPending, isError: q.isError };
}
