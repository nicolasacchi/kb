// TERMLINKS — is the dispatch board linkable from this terminal? The same probe (and cache entry) as
// `useDispatchEnabled`, but tolerant of a tree with no QueryClient (a bare panel in a unit test):
// there it reads as false instead of throwing.
import { useContext } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { DISPATCH_PROBE_OPTIONS } from "../hooks/useDispatch";

const NO_CLIENT = new QueryClient();

export function useIdLinkDispatch(): boolean {
  const qc = useContext(QueryClientContext);
  const q = useQuery(
    { ...DISPATCH_PROBE_OPTIONS, enabled: !!qc },
    qc ?? NO_CLIENT,
  );
  return !!qc && q.data?.kind === "ok";
}
