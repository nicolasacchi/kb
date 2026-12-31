// The repositories that are fetched for new projects, as the host says. Asked again and again only while one is under
// way, by whoever follows them.

import { useQuery, type QueryClient } from "@tanstack/react-query";
import { fetchClones, type TermClone } from "./clonesApi";
import { setClonesCount } from "./clonesCount";

export const CLONES_KEY = ["term", "clones"] as const;
export const ASK_AGAIN_MS = 1_500;

/** It runs, or its session is about to start. */
const goesOn = (c: TermClone): boolean => c.state === "making" || (c.state === "made" && c.waits && c.term === undefined);

export function useClones(follow: boolean): readonly TermClone[] | undefined {
  return useQuery({
    queryKey: CLONES_KEY,
    queryFn: ({ signal }) => fetchClones(signal),
    enabled: follow,
    staleTime: 1_000,
    retry: false,
    refetchOnWindowFocus: true,
    refetchInterval: (q) => (q.state.data?.some(goesOn) === true ? ASK_AGAIN_MS : false),
  }).data;
}

/** What the host just said of one; `instead`: the one it takes the place of. */
export function putClone(qc: QueryClient, clone: TermClone, instead?: string): void {
  qc.setQueryData<TermClone[]>(CLONES_KEY, (was) => [...(was ?? []).filter((c) => c.key !== clone.key && c.key !== instead), clone]);
  // Whoever shows them starts to ask.
  setClonesCount(1);
}

export function dropClone(qc: QueryClient, key: string): void {
  const rest = (qc.getQueryData<TermClone[]>(CLONES_KEY) ?? []).filter((c) => c.key !== key);
  qc.setQueryData<TermClone[]>(CLONES_KEY, rest);
  setClonesCount(rest.filter((c) => c.term === undefined).length);
}
