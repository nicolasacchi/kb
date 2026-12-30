// AGENTSUI - the polls of the Agents panel (`GET /api/terms/{id}/agents`, `kb-agents/1`).
//
// Invariant #23: `["term","agents",termId,sid]` is a finite-stale poll with no SSE tie: the agents write files on
// the host and nobody sends an event. Every 3 s while the list is on screen, every 10 s for the one line and for the
// count on the tab; only while the page is visible, and only while the session works or an agent is open (a session
// that waits for a workflow is itself idle). One read when that ends, which brings the last states.
//
// Slower: 10 s after a read that failed (what was read stays) and while files are still to be read; 60 s after an
// answer without a list, and for an idle session whose harness reports background agents that the list does not
// have. An answer without a list does not end the poll of agents that were open before it: a restart of the runner
// or of the daemon gives such answers for a while. Nothing is persisted, and no stream is opened (#24).

import { useContext, useEffect, useRef, useSyncExternalStore } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { fetchAgentTail, fetchTermAgents } from "../api/termAgents";
import { unavailableTail, type TailAnswer, type TailReason, type TailResult } from "../api/convTail";
import type { TermAgentRun } from "../api/generated/TermAgentRun";
import type { TermAgentsAnswer } from "../api/generated/TermAgentsAnswer";
import type { TermAgentsReason } from "../api/generated/TermAgentsReason";
import { completeTail } from "./useConvTail";

export const AGENTS_LIST_MS = 3_000;
export const AGENTS_LINE_MS = 10_000;
export const AGENTS_OFF_MS = 60_000;
/** The daemon reads the files at most once in 2 s: a last read waits longer than that. */
export const AGENTS_LAST_MS = 3_000;

export const termAgentsKey = (termId: string, sid: string) => ["term", "agents", termId, sid] as const;
export const termAgentRunKey = (termId: string, sid: string, run: string) => ["term", "agents", termId, sid, "run", run] as const;
export const agentTailKey = (termId: string, sid: string, run: string | undefined, agent: string) =>
  ["term", "agents", termId, sid, "tail", run ?? "", agent] as const;

let inert: QueryClient | null = null;
/** With no provider (a bare render) the hooks are inert: their queries are never enabled. */
export const inertClient = (): QueryClient => (inert ??= new QueryClient());

export function subscribeVisibility(cb: () => void): () => void {
  document.addEventListener("visibilitychange", cb);
  return () => document.removeEventListener("visibilitychange", cb);
}
export const isVisible = (): boolean => document.visibilityState !== "hidden";

/** An answer of another session (the terminal was bound anew) says nothing about this one. */
const isOf = (a: TermAgentsAnswer, sid: string): boolean => a.available && (a.session_id === undefined || a.session_id === sid);

export interface TermAgents {
  /** The list; null while there is none to show. */
  answer: TermAgentsAnswer | null;
  /** The runner of the host is too old to list agents. */
  tooOld: boolean;
  /** When the answer came (epoch ms). */
  receivedAt: number;
  /** There was an answer or a failure, and still no list: not merely "not read yet". */
  failed?: boolean;
  /** `answer` is an older one: the last read failed. */
  stale?: boolean;
  /** Why there is no list, as the daemon said it. */
  reason?: TermAgentsReason;
}

export const NO_AGENTS: TermAgents = { answer: null, tooOld: false, receivedAt: 0 };
const UNREAD_AGENTS: TermAgents = { ...NO_AGENTS, failed: true };

export interface TermAgentsOpts {
  /** The session has the turn and works. */
  working: boolean;
  /** The list is on screen. */
  list?: boolean;
  /** How many background agents the harness reports. */
  background?: number;
}

/** A runner that did not answer is a read that failed, as a daemon in trouble is: what was read before stays. */
async function readList(termId: string, run: string | undefined, signal: AbortSignal): Promise<TermAgentsAnswer | null> {
  const a = await fetchTermAgents(termId, run, signal);
  if (a?.reason === "unavailable") throw new Error("agents unavailable");
  return a;
}

/** `sid`: the terminal's verified session; absent asks nothing. */
export function useTermAgents(termId: string, sid: string | undefined, o: TermAgentsOpts): TermAgents {
  const provider = useContext(QueryClientContext);
  const visible = useSyncExternalStore(subscribeVisibility, isVisible, () => true);
  const pace = o.list === true ? AGENTS_LIST_MS : AGENTS_LINE_MS;
  const background = (o.background ?? 0) > 0;
  const asked = provider !== undefined && !!sid;
  const usable = (a: TermAgentsAnswer | null | undefined): boolean => a !== null && a !== undefined && isOf(a, sid ?? "");
  /** How many agents the last list of this session had open: an answer without a list does not say that they ended. */
  const slot = `${termId}\n${sid ?? ""}`;
  const known = useRef({ slot, open: 0 });
  const knownOpen = (): number => (known.current.slot === slot ? known.current.open : 0);
  const q = useQuery<TermAgentsAnswer | null>(
    {
      queryKey: termAgentsKey(termId, sid ?? ""),
      enabled: asked && visible,
      // A null is an answer too: the daemon has no such list.
      staleTime: (query) => (query.state.data !== undefined && !usable(query.state.data) ? AGENTS_OFF_MS : AGENTS_LIST_MS),
      refetchInterval: (query) => {
        const { data: a, status } = query.state;
        if (a === undefined) return status === "error" ? AGENTS_OFF_MS : o.working ? pace : false;
        if (!usable(a)) return o.working || background || knownOpen() > 0 ? AGENTS_OFF_MS : false;
        if (o.working || (a?.open ?? 0) > 0) return status === "error" ? AGENTS_LINE_MS : pace;
        if (a?.partial === true) return AGENTS_LINE_MS;
        return background ? AGENTS_OFF_MS : false;
      },
      retry: false,
      queryFn: ({ signal }) => readList(termId, undefined, signal),
    },
    provider ?? inertClient(),
  );

  const good = usable(q.data);
  if (good) known.current = { slot, open: q.data?.open ?? 0 };
  const live = o.working || knownOpen() > 0;
  // A null says that this daemon has no list at all: there are no last states to read.
  const last = asked && q.data !== null;
  const was = useRef(live);
  const refetch = useRef(q.refetch);
  refetch.current = q.refetch;
  useEffect(() => {
    const ended = was.current && !live;
    was.current = live;
    if (!ended || !last) return;
    const h = window.setTimeout(() => {
      if (isVisible()) void refetch.current({ cancelRefetch: false });
    }, AGENTS_LAST_MS);
    return () => window.clearTimeout(h);
  }, [live, last]);

  if (q.data === undefined || q.data === null) return q.data === null || q.isError ? UNREAD_AGENTS : NO_AGENTS;
  const { reason } = q.data;
  return {
    answer: good ? q.data : null,
    tooOld: reason === "runner-too-old",
    receivedAt: q.dataUpdatedAt,
    ...(good && q.isError ? { stale: true } : {}),
    ...(!good && reason !== undefined ? { reason } : {}),
  };
}

/** The agents of an older run, which the list sends as one line. It has ended, so it is read once and kept. */
export function useTermAgentRun(termId: string, sid: string, run: string, on: boolean): { answer: TermAgentsAnswer | null; failed: boolean } {
  const provider = useContext(QueryClientContext);
  const q = useQuery<TermAgentsAnswer | null>(
    {
      queryKey: termAgentRunKey(termId, sid, run),
      enabled: provider !== undefined && on,
      // Files that were still to be read are asked for again.
      staleTime: ({ state: { data } }) => (data?.available === true && !data.partial ? Infinity : AGENTS_LIST_MS),
      refetchInterval: ({ state }) => (state.status === "error" || state.data?.partial === true ? AGENTS_LINE_MS : false),
      retry: false,
      queryFn: ({ signal }) => readList(termId, run, signal),
    },
    provider ?? inertClient(),
  );
  const answer = q.data && isOf(q.data, sid) ? q.data : null;
  return { answer, failed: q.isError || (q.data !== undefined && answer === null) };
}

/**
 * A run with its agents: the list has them for the runs that go on and for the newest one, and for any other they
 * are asked for. A run that was read here before stays as it was until then, so its rows never go away for a moment.
 */
export function useRunAgents(termId: string, sid: string, run: TermAgentRun): { full: TermAgentRun | null; failed: boolean } {
  const { answer, failed } = useTermAgentRun(termId, sid, run.id, run.agents_omitted);
  const seen = useRef<TermAgentRun | null>(null);
  const read = run.agents_omitted ? answer?.runs.find((r) => r.id === run.id && !r.agents_omitted) : run;
  if (read !== undefined) seen.current = read;
  const full = seen.current?.id === run.id ? seen.current : null;
  return { full, failed: failed || (answer !== null && read === undefined) };
}

const FAILED_TAIL: TailResult = unavailableTail(null);

/** Why a read of the turns can fail for a while; any other reason is an answer. */
const PASSING: ReadonlySet<TailReason> = new Set<TailReason>(["tail-unavailable", "unbound"]);

interface Held {
  key: string;
  cursor: string | undefined;
  result: TailResult;
}

/**
 * The turns of one agent: every 3 s while it is `open`, once more when it no longer is, then never. A read that
 * fails is tried again after 10 s, the last one too, and the turns that were read stay meanwhile.
 */
export function useAgentTail(termId: string, sid: string, run: string | undefined, agent: string, open: boolean): TailResult | undefined {
  const provider = useContext(QueryClientContext);
  const visible = useSyncExternalStore(subscribeVisibility, isVisible, () => true);
  const held = useRef<Held | null>(null);
  const queryKey = agentTailKey(termId, sid, run, agent);
  const q = useQuery<TailResult>(
    {
      queryKey,
      enabled: provider !== undefined && visible,
      staleTime: AGENTS_LIST_MS,
      refetchInterval: ({ state }) => {
        if (state.status === "error") return AGENTS_LINE_MS;
        return !open ? false : state.data?.available === false ? AGENTS_LINE_MS : AGENTS_LIST_MS;
      },
      retry: false,
      // The held turns keep their identity here already.
      structuralSharing: false,
      queryFn: async ({ signal }) => {
        const key = queryKey.join("\n");
        const mine = held.current?.key === key ? held.current : null;
        const r: TailAnswer = await fetchAgentTail(termId, agent, run, mine?.cursor, signal);
        if (signal.aborted) return r;
        // Thrown, so that the query keeps what it has.
        if (!r.available && PASSING.has(r.reason ?? "tail-unavailable")) throw new Error("agent turns unavailable");
        const result = completeTail(mine?.result, r);
        held.current = r.available ? { key, cursor: r.cursor, result } : null;
        return result;
      },
    },
    provider ?? inertClient(),
  );
  const was = useRef(open);
  const refetch = useRef(q.refetch);
  refetch.current = q.refetch;
  useEffect(() => {
    if (was.current && !open) void refetch.current();
    was.current = open;
  }, [open]);
  return q.data ?? (q.isError ? FAILED_TAIL : undefined);
}
