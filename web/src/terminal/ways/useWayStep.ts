// WAYS-BUTTON - how the last change of one terminal's conversation stands. A child of the terminals' key
// (`["terms", "way", id]`), so the events that read the list again (`term.state`, `session.link`) read it again in
// every browser. It is asked only where there was a change, and again and again only while one is under way.

import { useQuery } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { TermRow } from "../../api/terms";
import { pressOfTerm, subscribePressed } from "./pressed";
import { fetchWayStep } from "./waysApi";
import type { Pressed } from "./waysModel";

const POLL_MS = 1_500;

export const wayStepKey = (termId: string) => ["terms", "way", termId] as const;

export const usePressed = (termId: string): Pressed | null => {
  const read = (): Pressed | null => pressOfTerm(termId);
  return useSyncExternalStore(subscribePressed, read, read);
};

export function useWayStep(termId: string, row: Pick<TermRow, "origin"> | undefined, mine: Pressed | null): { step: TermWayStep | null; pending: boolean } {
  const origin = row?.origin;
  const on = mine !== null || (origin?.by === "you" && (origin.kind === "back" || origin.kind === "way"));
  const q = useQuery<TermWayStep | null>({
    queryKey: wayStepKey(termId),
    queryFn: ({ signal }) => fetchWayStep(termId, signal),
    enabled: on,
    staleTime: 15_000,
    retry: false,
    refetchInterval: (query) => (query.state.data?.state === "planned" ? POLL_MS : false),
  });
  return { step: on ? (q.data ?? null) : null, pending: on && q.isPending };
}
