// CVDATA: the Conversation view's turn windows. Server state in TanStack (#23):
// a CHILD of the conversation key (`["sessions","conversation",sid,"turns"]`), so
// the existing bridge (session.captured, per session) refetches it without an
// edit, and the observer is mounted only while the view is open.
//
// The queryFn reads ONLY its own key's cache. Freshness comes from a probe that
// sends this key's held `capture_gen`; the tail fetch returns turns and
// `capture_gen` in one response, so they can never disagree. Reading the parent
// conversation query's gen instead would race with its own refetch and could
// short-circuit a new capture away.

import { useCallback, useMemo, useRef } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  fetchFullTurn,
  fetchSessionTurns,
  fetchTurnsWithGen,
  probeConversationGen,
  type TurnsWithGen,
} from "../api/sessions";
import { conversationKey } from "./useConversation";
import {
  addWindow,
  continuesHeld,
  heldCount,
  loadedFrom as loadedFromOf,
  mergeTurns,
  NOTHING_LEFT,
  visibleTurnCount,
  withWays,
  type ConvTurnsValue,
  type LeftBehind,
} from "../terminal/convview/mergeTurns";
import type { Turn } from "../api/generated/Turn";

/** Tail window size. S1 estimate (fixture-derived) stays well under ~2 MB, so 40. */
export const WINDOW_TURNS = 40;
/**
 * CVPERF: the FIRST tail fetch (no held value) asks for this many turns only, about two
 * screens, so the first paint never waits for a full window. Older turns load on demand.
 */
export const OPEN_TURNS = 12;
/** Turns kept as the overlap anchor of a ranged refetch (the held tail's newest few). */
const REFETCH_OVERLAP = 3;
/** The server's highest ordinal (`u32`): an open-ended `A..` range is `A..MAX_ORDINAL`. */
const MAX_ORDINAL = 4294967295;
/**
 * `loadOlder` stops once this many NEW non-sidechain turns were added by THIS call
 * (a delta relative to the call start, not an absolute visible total: ruling kept so
 * each sentinel refire is guaranteed to reveal about one screenful more).
 */
export const OLDER_VISIBLE_TARGET = 20;
/** Hard cap on requests per `loadOlder` call. */
export const OLDER_MAX_REQUESTS = 5;
const THROUGH_CONCURRENCY = 2;

export const convTurnsKey = (sid: string | undefined) => [...conversationKey(sid), "turns"] as const;

export interface LoadOpts {
  onProgress?: (loaded: number, total: number) => void;
  signal?: AbortSignal;
}

const abortError = () => new DOMException("aborted", "AbortError");

function emptyValue(): ConvTurnsValue {
  return { total: 0, captureGen: "", windows: [] };
}

/** Commit a window onto the CURRENT held value (functional, so an in-flight refetch cannot drop it). */
function commitWindow(
  qc: QueryClient,
  sid: string,
  turns: Turn[],
  bounds: { from?: number; to?: number },
  startGen: string,
  left?: LeftBehind,
): boolean {
  const cur = qc.getQueryData<ConvTurnsValue>(convTurnsKey(sid));
  // A refetch moved to a new capture (or the entry is gone) while this page was in
  // flight: the page describes the old transcript, so it must not land next to the new tail.
  if (!cur || cur.captureGen !== startGen) return false;
  qc.setQueryData<ConvTurnsValue>(convTurnsKey(sid), addWindow(cur, turns, bounds, left));
  return true;
}

/** A 404 is surfaced by the fetcher as an empty result with total 0; never record it as a loaded range. */
const isMissing = (r: { turns: Turn[]; turnsTotal: number }) => r.turnsTotal === 0 && r.turns.length === 0;

export function useConvTurns(sid: string | undefined, opts: { enabled: boolean }) {
  const qc = useQueryClient();
  const key = convTurnsKey(sid);

  const query = useQuery<ConvTurnsValue>({
    queryKey: key,
    enabled: !!sid && opts.enabled,
    staleTime: Infinity,
    structuralSharing: false,
    queryFn: async ({ signal }) => {
      const held = qc.getQueryData<ConvTurnsValue>(key);
      if (held && held.captureGen) {
        const probe = await probeConversationGen(sid as string, held.captureGen, signal);
        if (probe.unchanged) return withWays(qc.getQueryData<ConvTurnsValue>(key) ?? held, probe.ways);
      }
      let tail: TurnsWithGen | null = null;
      const newest = held && held.captureGen ? held.windows[held.windows.length - 1] : undefined;
      if (held && newest) {
        // CVPERF: a refetch asks only for the held tail's last few turns and everything after
        // them (an open-ended ordinal range), so a capture ships the new turns, not 40.
        const a = Math.max(newest.from, newest.to - (REFETCH_OVERLAP - 1));
        const ranged = await fetchTurnsWithGen(sid as string, `${a}..${MAX_ORDINAL}`, signal);
        // A rewind or a replaced capture (nothing back, a smaller total, ids that disagree)
        // cannot be merged from a sliver: fall through to the plain tail window.
        if (ranged && ranged.turns.length > 0 && ranged.turnsTotal >= held.total && continuesHeld(held, ranged.turns)) {
          tail = ranged;
        }
      }
      // The first open asks for the small window; any fallback asks for the full tail window.
      if (!tail) tail = await fetchTurnsWithGen(sid as string, held && held.captureGen ? WINDOW_TURNS : OPEN_TURNS, signal);
      // Re-read after the await: a loadOlder chain may have committed windows meanwhile.
      const heldNow = qc.getQueryData<ConvTurnsValue>(key);
      if (!tail) return heldNow ?? emptyValue();
      return mergeTurns(heldNow, { total: tail.turnsTotal, captureGen: tail.captureGen, turns: tail.turns, left: tail.left, ways: tail.ways });
    },
  });

  const value = query.data;
  const olderInFlight = useRef<Promise<void> | null>(null);

  const loadOlderImpl = useCallback(
    async (o: { signal?: AbortSignal } = {}): Promise<void> => {
      if (!sid) return;
      const startGen = qc.getQueryData<ConvTurnsValue>(key)?.captureGen ?? "";
      const startVisible = visibleTurnCount(qc.getQueryData<ConvTurnsValue>(key));
      for (let req = 0; req < OLDER_MAX_REQUESTS; req++) {
        if (o.signal?.aborted) throw abortError();
        const cur = qc.getQueryData<ConvTurnsValue>(key);
        if (!cur) return;
        const from = loadedFromOf(cur);
        if (from === undefined || from <= 0 || heldCount(cur) >= cur.total) return;
        if (visibleTurnCount(cur) - startVisible >= OLDER_VISIBLE_TARGET) return;
        // Follow the lowest ordinal actually held; ordinals can be sparse.
        const a = Math.max(0, from - WINDOW_TURNS);
        const b = from - 1;
        const res = await fetchSessionTurns(sid, `${a}..${b}`, o.signal);
        if (isMissing(res)) return;
        if (!commitWindow(qc, sid, res.turns, { from: a, to: b }, startGen, res.left ?? NOTHING_LEFT)) return;
      }
    },
    [qc, sid],
  );

  // Two sentinel refires share one chain instead of fetching the same range twice.
  const loadOlder = useCallback(
    (o: { signal?: AbortSignal } = {}): Promise<void> => {
      if (olderInFlight.current) return olderInFlight.current;
      const p = loadOlderImpl(o).finally(() => {
        olderInFlight.current = null;
      });
      olderInFlight.current = p;
      return p;
    },
    [loadOlderImpl],
  );

  const loadThrough = useCallback(
    async (ordinal: number, o: LoadOpts = {}): Promise<void> => {
      if (!sid) return;
      const target = Math.max(0, ordinal);
      const initial = qc.getQueryData<ConvTurnsValue>(key);
      const startGen = initial?.captureGen ?? "";
      const startFrom = loadedFromOf(initial);
      if (!initial || startFrom === undefined || startFrom <= target) return;
      // Pre-split the gap [target, startFrom-1] into WINDOW_TURNS chunks and run 2 at a time.
      const ranges: Array<[number, number]> = [];
      for (let hi = startFrom - 1; hi >= target; hi -= WINDOW_TURNS) {
        ranges.push([Math.max(target, hi - WINDOW_TURNS + 1), hi]);
      }
      let next = 0;
      let done = 0;
      let stop = false;
      const worker = async () => {
        while (next < ranges.length && !stop) {
          if (o.signal?.aborted) throw abortError();
          const [a, b] = ranges[next++];
          const res = await fetchSessionTurns(sid, `${a}..${b}`, o.signal);
          if (isMissing(res) || !commitWindow(qc, sid, res.turns, { from: a, to: b }, startGen, res.left ?? NOTHING_LEFT)) {
            stop = true;
            return;
          }
          done += 1;
          o.onProgress?.(done, ranges.length);
        }
      };
      await Promise.all(Array.from({ length: Math.min(THROUGH_CONCURRENCY, ranges.length) }, worker));
    },
    [qc, sid],
  );

  const loadAll = useCallback(
    async (o: LoadOpts = {}): Promise<void> => {
      if (!sid) return;
      if (o.signal?.aborted) throw abortError();
      const res = await fetchSessionTurns(sid, "all", o.signal);
      qc.setQueryData<ConvTurnsValue>(key, (prev) => {
        const base = prev ?? emptyValue();
        const next = addWindow(base, res.turns, { from: 0 }, res.left ?? NOTHING_LEFT);
        return { ...next, total: Math.max(next.total, res.turnsTotal) };
      });
      o.onProgress?.(res.turns.length, res.turnsTotal);
    },
    [qc, sid],
  );

  // TURNSLIM: the one on-demand read behind a truncated tool result. The turn comes back in the
  // FULL shape and replaces the held lean one (same id, same capture); two asks for one ordinal
  // share a request.
  const fullInFlight = useRef(new Map<number, Promise<void>>());
  const loadFull = useCallback(
    (ordinal: number, o: { signal?: AbortSignal } = {}): Promise<void> => {
      if (!sid) return Promise.resolve();
      const open = fullInFlight.current.get(ordinal);
      if (open) return open;
      const startGen = qc.getQueryData<ConvTurnsValue>(key)?.captureGen ?? "";
      const p = (async () => {
        const turn = await fetchFullTurn(sid, ordinal, o.signal);
        if (!turn) return;
        const cur = qc.getQueryData<ConvTurnsValue>(key);
        let heldId: string | undefined;
        for (const w of cur?.windows ?? []) for (const t of w.turns) if (t.ordinal === ordinal) heldId = t.id;
        if (heldId !== turn.id) return;
        commitWindow(qc, sid, [turn], { from: ordinal, to: ordinal }, startGen);
      })().finally(() => {
        fullInFlight.current.delete(ordinal);
      });
      fullInFlight.current.set(ordinal, p);
      return p;
    },
    [qc, sid],
  );

  const turnsByOrdinal = useMemo(() => {
    const m = new Map<number, Turn>();
    for (const w of value?.windows ?? []) for (const t of w.turns) m.set(t.ordinal, t);
    return m;
  }, [value]);

  return {
    value,
    query,
    turnsByOrdinal,
    total: value?.total ?? 0,
    loadedFrom: loadedFromOf(value),
    visibleCount: visibleTurnCount(value),
    loadOlder,
    loadThrough,
    loadAll,
    loadFull,
  };
}
