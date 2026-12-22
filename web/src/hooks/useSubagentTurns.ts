// SUBAGTURNS - one subagent's own turns, for the Conversation view's subagent strip.
//
// Server state in TanStack (invariant 23): staleTime Infinity, no poll, no SSE wiring of its own.
// The key is a CHILD of the conversation key of the session whose capture holds the transcript
// (`["sessions","conversation",sid,"subagent-turns",agent]`): the parent session for a sidecar (`agent`
// is its `agent_id`), the subagent's own session when it was captured as one (`agent` null). So the
// existing bridge refetches it when that session is captured again, without an edit.
//
// The bridge also invalidates every conversation key on `session.state`, for any session, and the
// turns answer names no capture generation. A refetch therefore first asks the session's cheap
// conversation probe whether the capture moved, and keeps the held turns when it did not. The
// generation is read BEFORE the turns it is stored with: when a capture lands between the two, the
// held generation is the older one and the next probe refetches. The other order could hold old
// turns under a new generation for good.
//
// Turns are requested in the main list's windows (`fetchSubagentTurns`: the lean shape, the small
// tail first, older ranges on demand) and merged by the main list's own window helpers.
// With no provider (a bare render) the hook is inert: its query is never enabled.

import { useCallback, useContext, useRef } from "react";
import { QueryClient, QueryClientContext, useQuery, type QueryKey } from "@tanstack/react-query";
import { fetchSubagentTurns, probeConversationGen, type SubagentTurns } from "../api/sessions";
import type { Turn } from "../api/generated/Turn";
import { ownTurns } from "../terminal/convview/convSubagents";
import { addWindow, heldCount, loadedFrom, mergeTurns, type ConvTurnsValue } from "../terminal/convview/mergeTurns";
import { conversationKey } from "./useConversation";
import { OPEN_TURNS, WINDOW_TURNS } from "./useConvTurns";

export const subagentTurnsKey = (sid: string | undefined, agent: string | null) =>
  [...conversationKey(sid), "subagent-turns", agent] as const;

let inert: QueryClient | null = null;
const inertClient = (): QueryClient => (inert ??= new QueryClient());

export interface SubagentTurnsValue extends ConvTurnsValue {
  /** False when the daemon answered 404: the session has no capture, or it has no such subagent. */
  found: boolean;
  /** False when the capture has the subagent's row and no transcript for it. */
  available: boolean;
  /** The capture cap cut the middle out of the stored transcript. */
  truncated: boolean;
}

export interface SubagentTurnsState {
  /** The held turns; undefined until the first answer. */
  value: SubagentTurnsValue | undefined;
  /** The first read is in flight. */
  loading: boolean;
  /** The read failed and there is nothing held to show. */
  failed: boolean;
  /** The window below the lowest held ordinal; two calls share one request. */
  loadOlder(): Promise<void>;
  /** One turn in the full shape, swapped in for the held lean one (a truncated tool result). */
  loadFull(ordinal: number): Promise<void>;
}

/** A sidecar's turns are the subagent's own conversation (see `ownTurns`); a session's are kept as served. */
const intake = (turns: Turn[], agent: string | null): Turn[] => (agent !== null ? ownTurns(turns) : turns);

function valueOf(
  held: SubagentTurnsValue | undefined,
  res: SubagentTurns,
  captureGen: string,
  agent: string | null,
): SubagentTurnsValue {
  return {
    ...mergeTurns(held, { total: res.turnsTotal, captureGen, turns: intake(res.turns, agent) }),
    found: res.found,
    available: res.subagent?.available ?? true,
    truncated: res.subagent?.truncated ?? false,
  };
}

/**
 * Add a fetched window to the CURRENT held value. A refetch that moved to another capture (or a
 * dropped entry) while the page was in flight means the page describes the old transcript: it must
 * not land beside the new tail.
 */
function commitWindow(
  client: QueryClient,
  key: QueryKey,
  startGen: string,
  turns: Turn[],
  bounds: { from: number; to: number },
): void {
  const cur = client.getQueryData<SubagentTurnsValue>(key);
  if (!cur || cur.captureGen !== startGen) return;
  client.setQueryData<SubagentTurnsValue>(key, { ...cur, ...addWindow(cur, turns, bounds) });
}

/**
 * `sid` is the session whose capture holds the transcript, `agent` the sidecar's `agent_id` there
 * (null for a session's own turns). Fetches only while `enabled`.
 */
export function useSubagentTurns(sid: string | undefined, agent: string | null, enabled: boolean): SubagentTurnsState {
  const provider = useContext(QueryClientContext);
  const on = provider !== undefined && !!sid && enabled;
  const client = provider ?? inertClient();
  const key = subagentTurnsKey(sid, agent);

  const query = useQuery<SubagentTurnsValue>(
    {
      queryKey: key,
      enabled: on,
      staleTime: Infinity,
      // Row identity is kept by the window helpers (`reuseHeld`), turn by turn.
      structuralSharing: false,
      queryFn: async ({ signal }) => {
        const held = client.getQueryData<SubagentTurnsValue>(key);
        let captureGen = "";
        if (held) {
          const probe = await probeConversationGen(sid as string, held.captureGen, signal);
          if (probe.unchanged) return client.getQueryData<SubagentTurnsValue>(key) ?? held;
          captureGen = probe.captureGen;
        }
        // The first open asks for the small window; a refetch asks for the full tail window.
        const spec = String(held ? WINDOW_TURNS : OPEN_TURNS);
        const res = await fetchSubagentTurns(sid as string, { agent, spec }, signal);
        // Re-read after the await: an older window may have been committed meanwhile.
        return valueOf(client.getQueryData<SubagentTurnsValue>(key), res, captureGen, agent);
      },
    },
    client,
  );

  const olderInFlight = useRef<Promise<void> | null>(null);
  const loadOlder = useCallback((): Promise<void> => {
    if (!sid) return Promise.resolve();
    if (olderInFlight.current) return olderInFlight.current;
    const k = subagentTurnsKey(sid, agent);
    const p = (async (): Promise<void> => {
      const cur = client.getQueryData<SubagentTurnsValue>(k);
      const from = loadedFrom(cur);
      if (!cur || from === undefined || from <= 0 || heldCount(cur) >= cur.total) return;
      // Follow the lowest ordinal actually held; an empty range still moves the cursor down.
      const a = Math.max(0, from - WINDOW_TURNS);
      const b = from - 1;
      const res = await fetchSubagentTurns(sid, { agent, spec: `${a}..${b}` });
      if (!res.found) return;
      commitWindow(client, k, cur.captureGen, intake(res.turns, agent), { from: a, to: b });
    })().finally(() => {
      olderInFlight.current = null;
    });
    olderInFlight.current = p;
    return p;
  }, [client, sid, agent]);

  const fullInFlight = useRef(new Map<number, Promise<void>>());
  const loadFull = useCallback(
    (ordinal: number): Promise<void> => {
      if (!sid) return Promise.resolve();
      const open = fullInFlight.current.get(ordinal);
      if (open) return open;
      const k = subagentTurnsKey(sid, agent);
      const startGen = client.getQueryData<SubagentTurnsValue>(k)?.captureGen ?? "";
      const p = (async (): Promise<void> => {
        const res = await fetchSubagentTurns(sid, { agent, spec: `${ordinal}..${ordinal}`, full: true });
        const turn = intake(res.turns, agent).find((t) => t.ordinal === ordinal);
        if (!turn) return;
        // Only the turn the list still holds under this ordinal is replaced.
        let heldId: string | undefined;
        for (const w of client.getQueryData<SubagentTurnsValue>(k)?.windows ?? []) {
          for (const t of w.turns) if (t.ordinal === ordinal) heldId = t.id;
        }
        if (heldId !== turn.id) return;
        commitWindow(client, k, startGen, [turn], { from: ordinal, to: ordinal });
      })().finally(() => {
        fullInFlight.current.delete(ordinal);
      });
      fullInFlight.current.set(ordinal, p);
      return p;
    },
    [client, sid, agent],
  );

  const value = query.data;
  return {
    value,
    loading: query.isLoading,
    failed: value === undefined && query.isError,
    loadOlder,
    loadFull,
  };
}
