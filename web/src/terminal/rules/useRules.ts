// The `["term","rules"]` query and its one mutation. No event tells of a change on another device: the list is read
// again when a page that shows it opens or gets the focus, and a write from an older one is refused by the daemon.

import { useCallback } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { TermsApiError } from "../../api/terms";
import { TERM_RULES_KEY, fetchMain, fetchRules, putRules, termMainKey, type TermRules } from "./rulesApi";

export function useTermRules(enabled = true) {
  return useQuery({
    queryKey: TERM_RULES_KEY,
    queryFn: ({ signal }) => fetchRules(signal),
    enabled,
    retry: false,
    refetchOnMount: "always",
    refetchOnWindowFocus: true,
  });
}

/** The main folder `cwd` belongs to, while `enabled`; undefined until the host has answered. A failure is no answer: null. */
export function useMainFolder(cwd: string, enabled: boolean): string | null | undefined {
  const on = enabled && cwd.startsWith("/");
  const { data, isLoading } = useQuery({
    queryKey: termMainKey(cwd),
    queryFn: ({ signal }) => fetchMain(cwd, signal),
    enabled: on,
    retry: false,
    staleTime: 60_000,
  });
  return isLoading ? undefined : (data ?? null);
}

/** Save one text against the revision this page shows. One that was changed elsewhere is read again first. */
export function useSaveRules(): (project: string | null, text: string) => Promise<void> {
  const qc = useQueryClient();
  return useCallback(
    async (project, text) => {
      const rev = qc.getQueryData<TermRules>(TERM_RULES_KEY)?.rev ?? 0;
      try {
        qc.setQueryData(TERM_RULES_KEY, await putRules({ project, text }, rev));
      } catch (e) {
        if (e instanceof TermsApiError && e.status === 412) await qc.refetchQueries({ queryKey: TERM_RULES_KEY });
        throw e;
      }
    },
    [qc],
  );
}
