// TERMLINKS — is the dispatch board linkable from this terminal? The same probe (and cache entry) as
// `useDispatchEnabled`, but tolerant of a tree with no QueryClient (a bare panel in a unit test):
// there it reads as false instead of throwing.
import { useContext } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { fetchDispatchList } from "../api/dispatch";
import { DISPATCH_PROBE_KEY } from "../hooks/useDispatch";

const NO_CLIENT = new QueryClient();

export function useIdLinkDispatch(): boolean {
  const qc = useContext(QueryClientContext);
  const q = useQuery(
    {
      queryKey: DISPATCH_PROBE_KEY,
      queryFn: ({ signal }) => fetchDispatchList({ limit: 1 }, signal),
      staleTime: Infinity,
      enabled: !!qc,
    },
    qc ?? NO_CLIENT,
  );
  return !!qc && q.data?.kind === "ok";
}
