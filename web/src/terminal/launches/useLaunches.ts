// The `["term","launches"]` query and its mutations. staleTime Infinity, never
// polls: the `term.launches` SSE event invalidates it through the shared bridge
// (api/queryClient.ts), and every successful mutation writes the answered list
// straight into the cache. Components never call fetch.
import { useMemo } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { TermsApiError } from "../../api/terms";
import { problemDetail } from "../hub/hubActions";
import {
  TERM_LAUNCHES_KEY,
  addLaunch,
  deleteLaunch,
  fetchLaunches,
  patchLaunch,
  type TermLaunch,
  type TermLaunchAdd,
  type TermLaunchList,
  type TermLaunchPatch,
} from "./launchesApi";

const NONE: readonly TermLaunch[] = [];

export interface SavedLaunches {
  items: readonly TermLaunch[];
  /** Why the daemon cannot read its file, or null. A daemon that does not answer at all shows no list. */
  broken: string | null;
  /** The first read is on its way. One that failed is not waited for, also while it is tried again. */
  loading: boolean;
}

export function useTermLaunches(): SavedLaunches {
  const q = useQuery({
    queryKey: TERM_LAUNCHES_KEY,
    queryFn: ({ signal }) => fetchLaunches(signal),
    staleTime: Infinity,
  });
  const e = q.error;
  const broken =
    e instanceof TermsApiError && e.type?.startsWith("urn:kb:errors:launches-") ? problemDetail(e.message) : null;
  return { items: q.data?.items ?? NONE, broken, loading: q.isPending && q.failureCount === 0 };
}

export interface LaunchActions {
  add: (launch: TermLaunchAdd) => Promise<TermLaunchList>;
  patch: (id: string, patch: TermLaunchPatch) => Promise<TermLaunchList>;
  /** `seen` is the revision the operator decided on (`rev()` before the question). */
  remove: (id: string, seen: number) => Promise<TermLaunchList>;
  /** The revision of the list as this page last read it. */
  rev: () => number;
  /** One saved launch as this page last read it. */
  current: (id: string) => TermLaunch | undefined;
}

/**
 * A patch sends the CACHED rev, and every mutation caches the answer. One that was
 * refused because the list, or the entry, is not the one this page showed reads
 * the list again before it rejects.
 */
export function useLaunchActions(): LaunchActions {
  const qc = useQueryClient();
  return useMemo(() => {
    const cached = () => qc.getQueryData<TermLaunchList>(TERM_LAUNCHES_KEY);
    const rev = () => cached()?.rev ?? 0;
    const run = async (write: Promise<TermLaunchList>): Promise<TermLaunchList> => {
      try {
        const list = await write;
        qc.setQueryData(TERM_LAUNCHES_KEY, list);
        return list;
      } catch (e) {
        if (e instanceof TermsApiError && (e.status === 412 || e.status === 404)) {
          await qc.refetchQueries({ queryKey: TERM_LAUNCHES_KEY });
        }
        throw e;
      }
    };
    return {
      add: (launch) => run(addLaunch(launch)),
      patch: (id, patch) => run(patchLaunch(id, patch, rev())),
      remove: (id, seen) => run(deleteLaunch(id, seen)),
      rev,
      current: (id) => cached()?.items.find((l) => l.id === id),
    };
  }, [qc]);
}

export const CHANGED_ELSEWHERE = "The saved launches changed on another device. They are loaded again: check, then try again.";
export const DELETED_ELSEWHERE = "This saved launch was deleted on another device.";

/** Why a write was refused, in words. */
export function writeRefusal(e: unknown): string {
  if (!(e instanceof TermsApiError)) return e instanceof Error ? e.message : String(e);
  if (e.status === 412) return CHANGED_ELSEWHERE;
  if (e.status === 404) return DELETED_ELSEWHERE;
  return problemDetail(e.message);
}
