// TAILSPA - the Conversation view's poll of the terminal tier's live tail
// (`GET /api/terms/{id}/conversation/tail`, `kb-conv-tail/1`).
//
// Invariant #23: the key `["term","conversation","tail",termId,sid,after]` is a finite-stale poll with
// no SSE tie (3 s while the view is open and the session is working; one read when a finished turn is not captured). This is the route's JSON, which
// is allowed in TanStack; terminal BYTES never are. No SharedWorker stream, no SSE kind (#24): a poll
// per open view, paused when the view is closed, the tab is hidden, the session is not working or the
// tail said it is unavailable (an old runner, a harness other than Claude and omp, no verified
// binding: no request for 60 s). Nothing is persisted; no localStorage.
//
// A daemon that offers a cursor is sent it back and answers only what changed; the turns are put
// together here, so everything after the hook sees a complete answer either way.

import { useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { keepPreviousData, QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import { fetchConvTail, type TailAnswer, type TailResult } from "../api/convTail";

export const TAIL_POLL_MS = 3_000;
export const TAIL_STALE_MS = 3_000;
/** How long a (terminal, session) that answered "unavailable" is left alone. */
export const TAIL_BACKOFF_MS = 60_000;

/** `after` is the newest captured turn id: a new capture is a new key, hence an immediate poll. */
export const convTailKey = (termId: string, sid: string, after: string | null) =>
  ["term", "conversation", "tail", termId, sid, after ?? "none"] as const;

/** The reasons that stop the poll for a while; `not-found` (no transcript yet) keeps polling. */
const BACKOFF_REASONS: ReadonlySet<string> = new Set(["unsupported-harness", "tail-unavailable", "unbound"]);

const offUntil = new Map<string, number>();
/** Test seam: forget every backoff. */
export function resetConvTailBackoff(): void {
  offUntil.clear();
}

let inert: QueryClient | null = null;
/** With no provider (a bare render) the hook is inert: its query is never enabled. */
const inertClient = (): QueryClient => (inert ??= new QueryClient());

function subscribeVisibility(cb: () => void): () => void {
  document.addEventListener("visibilitychange", cb);
  return () => document.removeEventListener("visibilitychange", cb);
}
const isVisible = (): boolean => document.visibilityState !== "hidden";

/** The last answer in hand, and the cursor that names it to the daemon that gave it. */
interface Held {
  key: string;
  cursor: string;
  result: TailResult;
}

/** The complete answer `r` makes of what was held: closed turns stay, the open ones are replaced. */
function complete(held: TailResult | undefined, r: TailAnswer): TailAnswer {
  if (held === undefined || r.part === undefined) return r;
  const turns = r.part === "unchanged" ? held.turns : [...held.turns.filter((t) => !t.provisional), ...r.turns];
  return { ...r, turns, part: undefined };
}

export interface ConvTailState {
  /** ok = the last answer was a usable tail; off = capture-only behaviour (the default). */
  state: "ok" | "off";
  /** The last answer (possibly for an earlier `after`; the merge decides whether it still applies). */
  result: TailResult | undefined;
}

export interface ConvTailOpts {
  open: boolean;
  /** The bound session is working (the agent holds the turn): the poll runs only then. */
  working: boolean;
  /**
   * The capture is known to be behind or refused while nothing is working (a finished turn that no
   * capture holds): ONE read answers it, with no poll. Absent = false.
   */
  catchUp?: boolean;
  /** The captured turns have answered (the first window is in hand), so `after` is known. */
  ready: boolean;
  /** The newest non-sidechain turn id held from a capture, null when none. */
  after: string | null;
}

export function useConvTail(termId: string, sid: string, o: ConvTailOpts): ConvTailState {
  const provider = useContext(QueryClientContext);
  const visible = useSyncExternalStore(subscribeVisibility, isVisible, () => true);
  const bk = `${termId}\n${sid}`;
  const [tick, bump] = useState(0);
  const backedOff = (offUntil.get(bk) ?? 0) > Date.now();
  // `base`: the tail may be asked at all; `on`: it is wanted now (working, or one catch-up read).
  const base = provider !== undefined && o.open && o.ready && visible && !backedOff;
  const on = base && (o.working || o.catchUp === true);
  const fromRef = useRef<number | undefined>(undefined);
  const heldRef = useRef<Held | null>(null);
  const after = o.after;

  const q = useQuery<TailResult>(
    {
      queryKey: convTailKey(termId, sid, after),
      enabled: on,
      staleTime: TAIL_STALE_MS,
      refetchInterval: base && o.working ? TAIL_POLL_MS : false,
      placeholderData: keepPreviousData,
      retry: false,
      // The held turns keep their identity here already; comparing every body again finds nothing.
      structuralSharing: false,
      queryFn: async ({ signal }) => {
        const key = [currentDaemonBase(), bk, after ?? ""].join("\n");
        const held = heldRef.current?.key === key ? heldRef.current : null;
        const r = await fetchConvTail(termId, after, fromRef.current, signal, held?.cursor);
        // A poll the final read overtook says nothing about the daemon and must not replace what is held.
        if (signal.aborted) return r;
        const result = complete(held?.result, r);
        heldRef.current = r.available && r.cursor !== undefined ? { key, cursor: r.cursor, result } : null;
        if (r.available) fromRef.current = r.nextFrom;
        // The quiet minute starts here, before any render can schedule another tick.
        else if (r.reason && BACKOFF_REASONS.has(r.reason)) offUntil.set(bk, Date.now() + TAIL_BACKOFF_MS);
        return result;
      },
    },
    provider ?? inertClient(),
  );

  const data = q.data;
  const updated = q.dataUpdatedAt;
  // An answer that says "unavailable" for a standing reason silences the poll for a minute (the
  // query function records it); this re-renders so the gate closes.
  useEffect(() => {
    if ((offUntil.get(bk) ?? 0) > Date.now()) bump((n) => n + 1);
  }, [updated, bk]);
  useEffect(() => {
    const ms = (offUntil.get(bk) ?? 0) - Date.now();
    if (ms <= 0) return;
    const h = window.setTimeout(() => bump((n) => n + 1), ms + 5);
    return () => window.clearTimeout(h);
  }, [bk, tick]);

  // One last read when the agent hands the turn back, so the closed turn lands without waiting for
  // the next tick or a capture.
  const wasWorking = useRef(o.working);
  const refetchRef = useRef(q.refetch);
  refetchRef.current = q.refetch;
  const onRef = useRef(base);
  onRef.current = base;
  useEffect(() => {
    if (wasWorking.current && !o.working && onRef.current) void refetchRef.current();
    wasWorking.current = o.working;
  }, [o.working]);

  return { state: data?.available ? "ok" : "off", result: data };
}
