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
//
// LIVEWORDS: an answer may carry the message omp is writing now. Only then the poll runs every second
// (the text so far each time, a few KB as a rule and 200 KB at the very most; on the host one look whether
// the transcript grew). The daemon stops sending a message that ended, and the finished one can come one
// poll later: until the transcript has grown the last words stay, so the reader sees one or the other and
// never neither.

import { useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { keepPreviousData, QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import { fetchConvTail, type TailAnswer, type TailResult, type TailWriting } from "../api/convTail";

export const TAIL_POLL_MS = 3_000;
/** The poll while a message is being written and its text is known. */
export const TAIL_WRITING_MS = 1_000;
/** Words the daemon stopped sending are not kept longer than this: an answer may be given up. */
export const WORDS_LINGER_MS = 4_000;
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
export function completeTail(held: TailResult | undefined, r: TailAnswer): TailAnswer {
  if (held === undefined || r.part === undefined) return r;
  const turns = r.part === "unchanged" ? held.turns : [...held.turns.filter((t) => !t.provisional), ...r.turns];
  return { ...r, turns, part: undefined };
}

/** The words of the last answer that had some, and how large the transcript was then. */
interface Words {
  key: string;
  size: number;
  at: number;
  writing: TailWriting;
}

function sameBlocks(a: TailWriting["blocks"], b: TailWriting["blocks"]): boolean {
  return a.length === b.length && a.every((x, i) => x.kind === b[i].kind && x.text === b[i].text);
}

/** The words to show with an answer that has `writing`, after `last`. Unchanged blocks keep their identity. */
function nextWords(last: Words | null, key: string, size: number, writing: TailWriting | undefined, now: number): Words | null {
  const held = last?.key === key ? last : null;
  if (writing !== undefined) {
    const blocks = held && sameBlocks(held.writing.blocks, writing.blocks) ? held.writing.blocks : writing.blocks;
    return { key, size, at: now, writing: { ...writing, blocks } };
  }
  return held && held.size === size && now - held.at < WORDS_LINGER_MS ? held : null;
}

export interface ConvTailState {
  /** ok = the last answer was a usable tail; off = capture-only behaviour (the default). */
  state: "ok" | "off";
  /** The last answer (possibly for an earlier `after`; the merge decides whether it still applies). */
  result: TailResult | undefined;
  /** The message being written, until the finished one is in `result`. */
  writing: TailWriting | undefined;
  /** When `result` came (epoch ms), for ages that go on counting. */
  receivedAt: number;
}

/** Calls `poll` every `everyMs`, more or less, until what it answers is called. */
export type TailPace = (everyMs: number, poll: () => void) => () => void;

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
  /** Several tails on one page: one timer that polls for all of them. Must keep its identity. Absent = a timer of its own. */
  pace?: TailPace;
  /** A reader apart from the view: its own key, so its own cursor, words and timer. */
  scope?: string;
  /** That reader's poll while working, instead of the view's cadence. */
  pollMs?: number;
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
  const wordsRef = useRef<Words | null>(null);
  const workingRef = useRef(o.working);
  workingRef.current = o.working;
  const { after, pace } = o;

  const q = useQuery<TailResult>(
    {
      queryKey: o.scope === undefined ? convTailKey(termId, sid, after) : [...convTailKey(termId, sid, after), o.scope],
      enabled: on,
      staleTime: TAIL_STALE_MS,
      refetchInterval: (query) => (pace !== undefined || !base || !o.working ? false : (o.pollMs ?? (query.state.data?.writing ? TAIL_WRITING_MS : TAIL_POLL_MS))),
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
        const result = completeTail(held?.result, r);
        heldRef.current = r.available && r.cursor !== undefined ? { key, cursor: r.cursor, result } : null;
        if (r.available) fromRef.current = r.nextFrom;
        // The quiet minute starts here, before any render can schedule another tick.
        else if (r.reason && BACKOFF_REASONS.has(r.reason)) offUntil.set(bk, Date.now() + TAIL_BACKOFF_MS);
        // An agent that handed the turn back writes nothing: this answer holds the finished message.
        const own = workingRef.current && r.sessionId === sid;
        const now = Date.now();
        const words = own ? nextWords(wordsRef.current, bk, r.size, r.writing, now) : null;
        wordsRef.current = words;
        const writing = words === null ? undefined : { ...words.writing, secs: words.writing.secs + Math.floor((now - words.at) / 1000) };
        return { ...result, writing };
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
  // A read that is still on its way is not given up for the next one.
  const polls = base && o.working;
  const everyMs = data?.writing ? TAIL_WRITING_MS : TAIL_POLL_MS;
  useEffect(
    () => (pace !== undefined && polls ? pace(everyMs, () => void refetchRef.current({ cancelRefetch: false })) : undefined),
    [pace, polls, everyMs],
  );
  const onRef = useRef(base);
  onRef.current = base;
  useEffect(() => {
    if (wasWorking.current && !o.working && onRef.current) void refetchRef.current();
    wasWorking.current = o.working;
  }, [o.working]);

  // When the agent hands the turn back the words stay for the final read, which brings the message itself.
  const reading = o.working || wasWorking.current || q.isFetching;
  return { state: data?.available ? "ok" : "off", result: data, writing: reading ? data?.writing : undefined, receivedAt: updated };
}

/**
 * Whether the live tail alone can draw the conversation of session `sid`, which has no capture yet: there
 * are turns, or the first answer is being written (omp has no transcript before that). Never throws.
 */
export async function tailShows(termId: string, sid: string): Promise<boolean> {
  const r = await fetchConvTail(termId, null, undefined);
  return r.sessionId === sid && (r.available ? r.turns.length > 0 : r.reason === "not-found");
}
