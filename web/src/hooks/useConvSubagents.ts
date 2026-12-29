// SUBAG - the Conversation view's subagent strip: two reads the daemon already serves, merged
// into cards (terminal/convview/convSubagents.ts).
//
// Server state in TanStack (invariant 23), finite-by-event: staleTime Infinity, no poll, no SSE
// wiring of its own.
//  - The sidecar rows (`GET /api/sessions/{sid}/view?fields=subagents`) are a CHILD of the
//    conversation key (`["sessions","conversation",sid,"subagents"]`), so the existing bridge
//    refetches them exactly when it refetches the turns (session.captured and session.state,
//    both for this sid: the rows are this session's own capture), without an edit.
//  - The child sessions are the `children` lane of the session card, read under the card's OWN
//    key (`["sessions","card",sid]`): the view already holds that card for its code reader, so
//    this observer shares the entry and adds no request. A CHILD's state flip reaches it because
//    the bridge invalidates the whole card prefix on session.state, whichever session flipped.
// A failed read is an empty source, never an error state. With no provider (a bare render) the
// hook is inert: its queries are never enabled.

import { useContext, useMemo } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { fetchSessionCard, fetchSessionSubagents, type SessionCard, type SessionSubagents, type WorkflowAgents } from "../api/sessions";
import { mergeSubagents, type SidecarReader, type SubagentCard } from "../terminal/convview/convSubagents";
import { conversationKey } from "./useConversation";
import { SESSION_CARD_KEY } from "./useSessionCard";

export const convSubagentsKey = (sid: string | undefined) => [...conversationKey(sid), "subagents"] as const;

let inert: QueryClient | null = null;
const inertClient = (): QueryClient => (inert ??= new QueryClient());

export interface ConvSubagentsState {
  /** Child sessions first, then the sidecar rows no child claimed; empty while nothing is known. */
  cards: SubagentCard[];
  /** This session's own capture (where a sidecar transcript opens); null until a read names it. */
  reader: SidecarReader | null;
  /** What this session's workflows started, as of its last capture; undefined without workflow agents. */
  workflows?: WorkflowAgents;
}

export function useConvSubagents(sid: string | undefined, enabled: boolean): ConvSubagentsState {
  const provider = useContext(QueryClientContext);
  const on = provider !== undefined && !!sid && enabled;
  const client = provider ?? inertClient();

  const view = useQuery<SessionSubagents>(
    {
      queryKey: convSubagentsKey(sid),
      enabled: on,
      staleTime: Infinity,
      queryFn: ({ signal }) => fetchSessionSubagents(sid as string, signal),
    },
    client,
  );
  const card = useQuery<SessionCard>(
    {
      queryKey: SESSION_CARD_KEY(sid ?? ""),
      enabled: on,
      staleTime: Infinity,
      queryFn: ({ signal }) => fetchSessionCard(sid as string, signal),
    },
    client,
  );

  const sidecars = view.data?.subagents;
  // Not every answer carries the lane (an older daemon): read it as absent, not as a crash.
  const lane: Partial<SessionCard["children"]> | undefined = card.data?.children;
  const children = lane?.items;
  const cards = useMemo(() => mergeSubagents(children, sidecars), [children, sidecars]);

  // Sidecar rows exist only once the view read answered, and that answer names its own capture.
  const kb = view.data?.kb ?? "";
  const artifactId = view.data?.artifactId ?? "";
  const reader = useMemo<SidecarReader | null>(() => (kb && artifactId ? { kb, artifactId } : null), [kb, artifactId]);

  return { cards, reader, workflows: view.data?.workflows };
}
