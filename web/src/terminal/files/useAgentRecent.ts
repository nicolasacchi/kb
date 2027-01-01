// FILERECENT — the agent-written-files listing as a TanStack query. Key
// ["term","files",termId,"recent"]; finite staleTime and a manual `refetch`:
// the documented no-SSE-tie kind of exception (#23), so no polling and no
// stream.

import { useQuery } from "@tanstack/react-query";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import { listRecent } from "./agentRecentApi";
import { FILES_STALE_MS } from "./useFilesListing";

export const agentRecentKey = (termId: string) => ["term", "files", termId, "recent"] as const;

export function useAgentRecent(termId: string, enabled = true) {
  return useQuery<TermRecentAnswer>({
    queryKey: agentRecentKey(termId),
    queryFn: ({ signal }) => listRecent(termId, signal),
    enabled: enabled && termId !== "",
    staleTime: FILES_STALE_MS,
    retry: false,
    refetchOnWindowFocus: false,
  });
}
