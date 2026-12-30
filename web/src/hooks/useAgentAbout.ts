// AGENTVIEW - the polls of one agent's page (`GET /api/terms/{id}/agents/{agent}/about`, `/asked`, `/steps`).
//
// Invariant #23, as `useTermAgents` beside it: finite-stale polls with no SSE tie, keyed under the list's key. Every
// 3 s while the agent is open, or while its log is still being read; once more when it is no longer open; then never.
// 10 s after a read that failed, the last one too, and what was read stays meanwhile. Only while the page is visible
// and the agent's page is on screen (the hook is mounted there and nowhere else).
//
// An answer that has not changed is not sent again: the poll names the `rev` it holds, and "unchanged" keeps the held
// object, so nothing is drawn again. Nothing is persisted; keys hold ids and nothing of the session.

import { useContext, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { QueryClientContext, useQuery } from "@tanstack/react-query";
import { fetchAgentAbout, fetchAgentAsked, fetchAgentSteps } from "../api/agentAbout";
import type { TermAgentAbout } from "../api/generated/TermAgentAbout";
import type { TermAgentAskedText } from "../api/generated/TermAgentAskedText";
import type { TermAgentStepKind } from "../api/generated/TermAgentStepKind";
import type { TermAgentSteps } from "../api/generated/TermAgentSteps";
import { AGENTS_LINE_MS, AGENTS_LIST_MS, inertClient, isVisible, subscribeVisibility, termAgentsKey } from "./useTermAgents";

/** One agent of one terminal's session. `run`: the run it is listed under; absent for one the session started itself. */
export interface AgentId {
  termId: string;
  sid: string;
  run: string | undefined;
  agent: string;
}

export const agentAboutKey = (a: AgentId) => [...termAgentsKey(a.termId, a.sid), "about", a.run ?? "", a.agent] as const;
export const agentAskedKey = (a: AgentId) => [...termAgentsKey(a.termId, a.sid), "asked", a.run ?? "", a.agent] as const;
export const agentStepsKey = (a: AgentId, kind: TermAgentStepKind) => [...termAgentsKey(a.termId, a.sid), "steps", a.run ?? "", a.agent, kind] as const;

/** A runner that did not answer is a read that failed: what was read before stays, and it is tried again. */
function said<T extends { available: boolean; reason?: string }>(r: T | null): T | null {
  if (r !== null && !r.available && r.reason === "unavailable") throw new Error("agent unavailable");
  return r;
}

export interface AgentAbout {
  /** What the log says; null while there is nothing of it here. */
  about: TermAgentAbout | null;
  /**
   *   ready    `about` is there (an older answer while a read fails).
   *   loading  not known yet.
   *   failed   the last read failed and there was none before; it is tried again.
   *   none     the daemon has nothing for this agent, or no such route.
   */
  state: "ready" | "loading" | "failed" | "none";
}

const LOADING: AgentAbout = { about: null, state: "loading" };
const FAILED: AgentAbout = { about: null, state: "failed" };
const NONE: AgentAbout = { about: null, state: "none" };

/** `open`: the list says that the agent works. `on`: its page shows what is asked for. */
export function useAgentAbout(a: AgentId, open: boolean, on = true): AgentAbout {
  const provider = useContext(QueryClientContext);
  const visible = useSyncExternalStore(subscribeVisibility, isVisible, () => true);
  const client = provider ?? inertClient();
  const queryKey = agentAboutKey(a);
  const q = useQuery<TermAgentAbout | null>(
    {
      queryKey,
      enabled: provider !== undefined && on && visible,
      // Opened again it is read again, with its `rev`: what is held may be from while it worked.
      staleTime: AGENTS_LIST_MS,
      refetchInterval: ({ state: { data, status } }) => {
        if (status === "error") return AGENTS_LINE_MS;
        if (data === null) return false;
        return open || data?.partial === true ? AGENTS_LIST_MS : false;
      },
      retry: false,
      structuralSharing: false,
      queryFn: async ({ signal }) => {
        const held = client.getQueryData<TermAgentAbout | null>(queryKey) ?? null;
        // A partial answer grows: the daemon is not asked whether it is the same.
        const rev = held !== null && held.available && !held.partial ? held.rev : undefined;
        const r = said(await fetchAgentAbout(a.termId, a.agent, a.run, rev, signal));
        return r?.unchanged === true && held !== null ? held : r;
      },
    },
    client,
  );
  // The last words come after the list has said that it ended.
  const was = useRef({ key: queryKey.join("\n"), open });
  const refetch = useRef(q.refetch);
  refetch.current = q.refetch;
  const key = queryKey.join("\n");
  useEffect(() => {
    const ended = was.current.key === key && was.current.open && !open;
    was.current = { key, open };
    if (ended && on) void refetch.current();
  }, [key, open, on]);

  const { data, isError } = q;
  return useMemo(() => {
    if (data === undefined) return isError ? FAILED : LOADING;
    return data !== null && data.available ? { about: data, state: "ready" } : NONE;
  }, [data, isError]);
}

const askedQuery = (a: AgentId) => ({
  queryKey: agentAskedKey(a),
  // A request does not change once it was read. One that was not there is asked for again at the next press.
  staleTime: ({ state: { data } }: { state: { data?: TermAgentAskedText | null } }) => (data?.text === undefined ? 0 : Infinity),
  retry: false,
  queryFn: async ({ signal }: { signal: AbortSignal }): Promise<TermAgentAskedText | null> => said(await fetchAgentAsked(a.termId, a.agent, a.run, signal)),
});

/** The whole request, asked for once when it is opened. */
export function useAgentAsked(a: AgentId, on: boolean): { text: string | null; cut: boolean; failed: boolean } {
  const provider = useContext(QueryClientContext);
  const q = useQuery<TermAgentAskedText | null>({ ...askedQuery(a), enabled: provider !== undefined && on }, provider ?? inertClient());
  const text = q.data?.text ?? null;
  return { text, cut: q.data?.cut === true, failed: text === null && (q.isError || q.data !== undefined) };
}

/** The whole request now, for Copy and Quote; throws when it could not be read. */
export function useReadAsked(a: AgentId): () => Promise<string> {
  const provider = useContext(QueryClientContext);
  const { termId, sid, run, agent } = a;
  return useMemo(
    () => async () => {
      const r = await (provider ?? inertClient()).fetchQuery(askedQuery({ termId, sid, run, agent }));
      if (r?.text === undefined) throw new Error("request unavailable");
      return r.text;
    },
    [provider, termId, sid, run, agent],
  );
}

/**
 * The steps of one kind: read when the group is opened, and again when the agent's `rev` moved while it is open. The
 * rows that are there stay until the new ones came.
 */
export function useAgentSteps(a: AgentId, kind: TermAgentStepKind, rev: string | undefined, partial: boolean): { steps: TermAgentSteps | null; failed: boolean } {
  const provider = useContext(QueryClientContext);
  const visible = useSyncExternalStore(subscribeVisibility, isVisible, () => true);
  const q = useQuery<TermAgentSteps | null>(
    {
      queryKey: agentStepsKey(a, kind),
      enabled: provider !== undefined && visible,
      // Opened again it is read again: the agent may have gone on, or ended, while the line was closed.
      staleTime: 0,
      refetchInterval: ({ state: { data, status } }) => (status === "error" ? AGENTS_LINE_MS : data?.partial === true && partial ? AGENTS_LIST_MS : false),
      retry: false,
      queryFn: async ({ signal }) => said(await fetchAgentSteps(a.termId, a.agent, a.run, kind, signal)),
    },
    provider ?? inertClient(),
  );
  const refetch = useRef(q.refetch);
  refetch.current = q.refetch;
  const seen = useRef(rev);
  useEffect(() => {
    if (seen.current === rev) return;
    seen.current = rev;
    // A read that is on its way is from before: after the last `rev` nobody would ask again.
    void refetch.current();
  }, [rev]);
  const steps = q.data?.available === true ? q.data : null;
  return { steps, failed: steps === null && (q.isError || q.data !== undefined) };
}
