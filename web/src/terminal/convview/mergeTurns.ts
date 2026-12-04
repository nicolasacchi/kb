// CVDATA: pure merge of Conversation-view turn windows. No React, no fetch.
//
// A value is a set of DISJOINT, ordinal-sorted windows over one capture. The
// newest tail window is merged onto the held value only when the held windows
// provably describe the same transcript: at least one overlapping ordinal, every
// overlapping turn id equal, and the capture has not shrunk (a rewind or a
// replaced capture reuses ordinals with new ids / a smaller total).

import type { Turn } from "../../api/generated/Turn";

export interface TurnWindow {
  /** Lowest ordinal the window covers (the REQUESTED bound when known). */
  from: number;
  /** Highest ordinal the window covers. */
  to: number;
  /** Turns present in the window, ordinal-ascending. */
  turns: Turn[];
}

export interface ConvTurnsValue {
  total: number;
  captureGen: string;
  windows: TurnWindow[];
}

export interface TurnsTail {
  total: number;
  captureGen: string;
  turns: Turn[];
}

const byOrdinal = (a: Turn, b: Turn) => a.ordinal - b.ordinal;

/** Build a window from fetched turns; `from`/`to` default to the extremes present. */
export function windowOf(turns: Turn[], bounds?: { from?: number; to?: number }): TurnWindow {
  const sorted = [...turns].sort(byOrdinal);
  const lo = sorted.length ? sorted[0].ordinal : (bounds?.from ?? 0);
  const hi = sorted.length ? sorted[sorted.length - 1].ordinal : (bounds?.to ?? lo);
  return {
    from: Math.min(bounds?.from ?? lo, lo),
    to: Math.max(bounds?.to ?? hi, hi),
    turns: sorted,
  };
}

/** Union overlapping or ordinal-adjacent windows; later windows win on a shared ordinal. */
export function normalizeWindows(windows: TurnWindow[]): TurnWindow[] {
  const sorted = [...windows].sort((a, b) => a.from - b.from || a.to - b.to);
  const out: TurnWindow[] = [];
  for (const w of sorted) {
    const last = out[out.length - 1];
    if (last && w.from <= last.to + 1) {
      const seen = new Map<number, Turn>();
      for (const t of last.turns) seen.set(t.ordinal, t);
      for (const t of w.turns) seen.set(t.ordinal, t);
      out[out.length - 1] = {
        from: Math.min(last.from, w.from),
        to: Math.max(last.to, w.to),
        turns: [...seen.values()].sort(byOrdinal),
      };
    } else {
      out.push({ ...w, turns: [...w.turns] });
    }
  }
  return out;
}

/** True when `prev`'s turns and `incoming` agree wherever they overlap, and they overlap at least once. */
function sameTranscript(prev: TurnWindow[], incoming: Turn[]): boolean {
  const ids = new Map<number, string>();
  for (const t of incoming) ids.set(t.ordinal, t.id);
  let overlap = 0;
  for (const w of prev) {
    for (const t of w.turns) {
      const id = ids.get(t.ordinal);
      if (id === undefined) continue;
      if (id !== t.id) return false;
      overlap += 1;
    }
  }
  return overlap > 0;
}

/**
 * Merge the fresh tail onto the held value. Older windows survive only when
 * the overlap check passes AND `tail.total >= prev.total`; otherwise the result
 * is the tail window alone.
 */
export function mergeTurns(prev: ConvTurnsValue | undefined, tail: TurnsTail): ConvTurnsValue {
  const tailWindow = windowOf(tail.turns);
  const keep = !!prev && tail.total >= prev.total && sameTranscript(prev.windows, tail.turns);
  const windows = keep && prev ? normalizeWindows([...prev.windows, tailWindow]) : tail.turns.length ? [tailWindow] : [];
  return { total: tail.total, captureGen: tail.captureGen, windows };
}

/** Add a fetched window (older page, gap fill, load-all) to a held value; used under `setQueryData`. */
export function addWindow(
  prev: ConvTurnsValue,
  turns: Turn[],
  bounds?: { from?: number; to?: number },
): ConvTurnsValue {
  return { ...prev, windows: normalizeWindows([...prev.windows, windowOf(turns, bounds)]) };
}

/** Non-sidechain turns across every window. */
export function visibleTurnCount(v: ConvTurnsValue | undefined): number {
  if (!v) return 0;
  let n = 0;
  for (const w of v.windows) for (const t of w.turns) if (!t.sidechain) n += 1;
  return n;
}

/** Lowest ordinal held (the paging cursor), or undefined when nothing is held. */
export function loadedFrom(v: ConvTurnsValue | undefined): number | undefined {
  return v && v.windows.length ? v.windows[0].from : undefined;
}

/** Total turns held across windows. */
export function heldCount(v: ConvTurnsValue | undefined): number {
  return v ? v.windows.reduce((n, w) => n + w.turns.length, 0) : 0;
}
