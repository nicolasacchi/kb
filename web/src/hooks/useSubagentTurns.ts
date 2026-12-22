// SUBAGTURNS - one subagent's own turns, for the Conversation view's subagent strip.
//
// Server state in TanStack (invariant 23): staleTime Infinity, no poll, no SSE wiring of its own.
// The key is a CHILD of the conversation key of the session whose capture holds the transcript
// (`["sessions","conversation",sid,"subagent-turns",agent,digest]`): the parent session for a
// sidecar (`agent` is its `agent_id`), the subagent's own session when it was captured as one
// (`agent` and `digest` null). So the existing bridge refetches it when that session is captured
// again, without an edit.
//
// Two signals say that held turns are out of date, and either one is enough:
//  - The capture generation. The bridge invalidates every conversation key on `session.state`, for
//    any session, and the turns answer names no generation. A refetch therefore first asks the
//    session's cheap conversation probe whether the capture moved, and keeps the held turns when it
//    did not. The generation is read BEFORE the turns it is stored with (from the probe, or on the
//    first read from the session's own turn list when one is open): when a capture lands between
//    the two, the held generation is the older one and the next probe refetches. The other order
//    could hold old turns under a new generation for good.
//  - A sidecar's row digest (`cardDigest`). A capture can store a sidecar's text anew without
//    moving the generation; the row's figures move with it. The digest is part of the key, so turns
//    are only ever shown under the figures they were read with: a changed digest is a new entry and
//    a new read, whatever the probe says and whether or not the card was open when it changed. The
//    last turns stay on screen until the new ones arrive.
//
// A session's own turns are requested in the main list's windows (`fetchSubagentTurns`: the lean
// shape, the small tail first, older ranges on demand). A sidecar is read whole in one request: the
// capture caps one agent's stored transcript, so it is bounded. Both are merged by the main list's
// own window helpers. With no provider (a bare render) the hook is inert: its query is never enabled.

import { useCallback, useContext, useRef } from "react";
import { keepPreviousData, QueryClient, QueryClientContext, useQuery, type QueryKey } from "@tanstack/react-query";
import { fetchSubagentTurns, probeConversationGen, type SubagentTurns } from "../api/sessions";
import type { Turn } from "../api/generated/Turn";
import { ownTurns } from "../terminal/convview/convSubagents";
import { addWindow, heldCount, loadedFrom, mergeTurns, type ConvTurnsValue } from "../terminal/convview/mergeTurns";
import { conversationKey } from "./useConversation";
import { convTurnsKey, OPEN_TURNS, WINDOW_TURNS } from "./useConvTurns";

/** `digest` is a sidecar's row digest; null for a session's own turns. */
export const subagentTurnsKey = (sid: string | undefined, agent: string | null, digest: string | null = null) =>
  [...conversationKey(sid), "subagent-turns", agent, digest] as const;

/**
 * Every turn of a sidecar: an ordinal range up to the server's highest ordinal (`u32`). It is still
 * a windowed read, so a large tool result comes as a stub that `loadFull` opens; `turns=all` would
 * send every body.
 */
export const SIDECAR_TURNS = "0..4294967295";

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
  /** A session's own turns: the window below the lowest held ordinal; two calls share one request. */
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
 * (null for a session's own turns) and `digest` that sidecar row's digest (ignored without an
 * agent). Fetches only while `enabled`.
 */
export function useSubagentTurns(
  sid: string | undefined,
  agent: string | null,
  enabled: boolean,
  digest: string | null = null,
): SubagentTurnsState {
  const provider = useContext(QueryClientContext);
  const on = provider !== undefined && !!sid && enabled;
  const client = provider ?? inertClient();
  const keyDigest = agent !== null ? digest : null;
  const key = subagentTurnsKey(sid, agent, keyDigest);
  // What this card showed last, under whatever digest: the rows a new read can keep the identity of.
  const shown = useRef<SubagentTurnsValue | undefined>(undefined);

  const query = useQuery<SubagentTurnsValue>(
    {
      queryKey: key,
      enabled: on,
      staleTime: Infinity,
      // Row identity is kept by the window helpers (`reuseHeld`), turn by turn.
      structuralSharing: false,
      placeholderData: keepPreviousData,
      queryFn: async ({ signal }) => {
        const held = client.getQueryData<SubagentTurnsValue>(key);
        let captureGen: string;
        if (held) {
          const probe = await probeConversationGen(sid as string, held.captureGen, signal);
          if (probe.unchanged) return client.getQueryData<SubagentTurnsValue>(key) ?? held;
          captureGen = probe.captureGen;
        } else {
          // The session's own turn list, when one is open, already names its capture: no request.
          captureGen = client.getQueryData<ConvTurnsValue>(convTurnsKey(sid))?.captureGen ?? "";
        }
        // A session: the small window on the first open, the full tail window on a refetch.
        const spec = agent !== null ? SIDECAR_TURNS : String(held ? WINDOW_TURNS : OPEN_TURNS);
        const res = await fetchSubagentTurns(sid as string, { agent, spec }, signal);
        // Re-read after the await: an older window may have been committed meanwhile.
        return valueOf(client.getQueryData<SubagentTurnsValue>(key) ?? shown.current, res, captureGen, agent);
      },
    },
    client,
  );
  if (query.data !== undefined) shown.current = query.data;

  const olderInFlight = useRef<Promise<void> | null>(null);
  const loadOlder = useCallback((): Promise<void> => {
    if (!sid) return Promise.resolve();
    if (olderInFlight.current) return olderInFlight.current;
    const k = subagentTurnsKey(sid, agent, keyDigest);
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
  }, [client, sid, agent, keyDigest]);

  const fullInFlight = useRef(new Map<number, Promise<void>>());
  const loadFull = useCallback(
    (ordinal: number): Promise<void> => {
      if (!sid) return Promise.resolve();
      const open = fullInFlight.current.get(ordinal);
      if (open) return open;
      const k = subagentTurnsKey(sid, agent, keyDigest);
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
    [client, sid, agent, keyDigest],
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
