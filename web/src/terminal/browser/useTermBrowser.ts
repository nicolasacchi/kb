// Whether the agent of a terminal has a browser open, for the doors that lead to it.
//
// `["term","browser",id]` is a finite-stale read with no SSE tie (#23): no event says that a page was opened. It is read
// when a door is drawn, every 10 s while one is on a page that is on screen, and once when the view closes. Only one
// word is kept: never the address, never what the page says. An answer with nothing to show (a daemon or a runner that
// is too old, the switch off) shows no door.

import { useContext } from "react";
import { QueryClientContext, useQuery } from "@tanstack/react-query";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import { useIdentity } from "../../hooks/useArtifactHost";
import { inertClient } from "../../hooks/useTermAgents";
import { readBrowser } from "./browserApi";

export const termBrowserKey = (termId: string) => ["term", "browser", termId] as const;
export const TERM_BROWSER_MS = 10_000;

/** The daemon has the shared browser and it is switched on. */
export function useBrowserOffered(): boolean {
  return useIdentity()?.terminal?.browser === true;
}

const OPEN: ReadonlySet<string> = new Set(["idle", "agent", "person"]);

/** Who has the browser of the terminal; null while none is open or none is offered. */
export function useTermBrowser(termId: string): TermBrowserStatus["state"] | null {
  const provider = useContext(QueryClientContext);
  const offered = useBrowserOffered();
  const q = useQuery(
    {
      queryKey: termBrowserKey(termId),
      queryFn: async ({ signal }) => (await readBrowser(termId, signal)).state,
      enabled: provider !== undefined && offered && termId !== "",
      staleTime: TERM_BROWSER_MS,
      refetchInterval: TERM_BROWSER_MS,
      retry: false,
    },
    provider ?? inertClient(),
  );
  // A read that failed says nothing about what is open now.
  const state = offered && !q.isError ? q.data : undefined;
  return state !== undefined && OPEN.has(state) ? state : null;
}
