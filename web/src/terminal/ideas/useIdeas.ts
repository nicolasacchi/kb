// The `["ideas"]` query. The `ideas.changed` event invalidates it through the shared bridge (api/queryClient.ts), so
// what an agent writes down shows on every open page.

import { useQuery } from "@tanstack/react-query";
import { useCallback, useMemo } from "react";
import { problemDetail } from "../hub/hubActions";
import { toast } from "../../lib/toast";
import type { Point } from "../points/points";
import { IDEAS_KEY, addIdea, fetchIdeas } from "./ideasApi";
import { ideaOf } from "./ideas";

export function useIdeas() {
  return useQuery({ queryKey: IDEAS_KEY, queryFn: ({ signal }) => fetchIdeas(signal), staleTime: Infinity, retry: false });
}

export const why = (e: unknown): string => (e instanceof Error ? problemDetail(e.message) : String(e));

/** Write points of an answer down as ideas of the project in `cwd`. Undefined where the folder is not known. */
export function useKeepPoints(cwd: string | null | undefined, project: string | undefined, harness: string, session: string): ((points: readonly Point[]) => void) | undefined {
  const keep = useCallback(
    (points: readonly Point[]): void => {
      if (!cwd) return;
      const ideas = points.map((p) => ideaOf(p, { cwd, project, harness, session })).filter((i) => i !== null);
      // One after the other: they keep the answer's order.
      const all = async (): Promise<void> => {
        for (const idea of ideas) await addIdea(idea);
      };
      all().then(
        () => toast.ok(ideas.length === 1 ? "Kept as an idea" : `Kept as ${ideas.length} ideas`),
        (e: unknown) => toast.err(`Not kept: ${why(e)}`),
      );
    },
    [cwd, project, harness, session],
  );
  return useMemo(() => (cwd ? keep : undefined), [cwd, keep]);
}
