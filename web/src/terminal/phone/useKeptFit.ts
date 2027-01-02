// The kept fit's second hand (the rule is in `fitPhone.ts`): after the grid, the text size, the width of the view,
// the connection or the page being shown changed, and things have settled, look once whether a column is cut, and
// take the grid again when it is this browser's to take. No look reads anything per write of the terminal.
//
// It cannot go back and forth with another client: a grid that was already answered with a take is not answered
// again until the reader's side changes (the view, the text size, the page shown again, a new connection, a press
// on Fit); and a size another browser chose, a local attach's and any other owner's are left alone, as by a
// desktop window that only follows its own size. Who owns it is read from the list right before the take.

import { useCallback, useEffect, useRef } from "react";
import { ownerClass } from "../gridOwner";
import type { KeptFit } from "./fitKept";
import { fitDims, keptTake, type PhoneMeasure } from "./fitPhone";
import { KB_MIN_DELTA_PX, keyboardOpen } from "./keyboardOpen";

/** The view turns, the keyboard goes and a pinch ends within this; a change starts it over. */
export const KEPT_SETTLE_MS = 300;
/** A list that could not be read, or a take that failed (a network that is just waking up), is tried once more. */
export const KEPT_RETRY_MS = 3000;
/** A view that stays short for this long with no keyboard on it is as high as it is (split screen). */
export const KEPT_SHORT_MS = 1500;

/** What the view was when it was last looked at; the width and the ratio in `box`. */
export interface FitView {
  box: string;
  font: number;
  /** Its height in CSS px: a reason to look again (the keyboard went), not another view. */
  height: number;
}

export interface KeptFitArgs {
  termId: string;
  /** The view at the last fit; null: this phone does not keep the terminal fitted. */
  kept: KeptFit | null;
  live: boolean;
  grid: { cols: number; rows: number } | null;
  /** Absent: nothing is known of the view, and nothing is taken. */
  view: FitView | undefined;
  /** The owner as last known: a change is a reason to look again. */
  owner: string | null | undefined;
  measure: () => PhoneMeasure | null;
  /** The owner by a list read made now; undefined when nobody can say. */
  readOwner: () => Promise<string | null | undefined>;
  /** `fit` is the view to remember with it: only for a width that had none, or a height above the one known. False when it was not taken. */
  take: (dims: { cols: number; rows: number }, owner: string | null, fit: KeptFit | null) => Promise<boolean>;
}

const gridKey = (g: { cols: number; rows: number } | null): string => (g ? `${g.cols}x${g.rows}` : "");
const viewKey = (v: FitView | undefined): string => (v ? `${v.box}|${v.font}` : "");

/** Returns what a press on Fit calls: it starts afresh. */
export function useKeptFit(args: KeptFitArgs): () => void {
  const latest = useRef(args);
  latest.current = args;
  const st = useRef({ answered: new Set<string>(), seen: "", font: null as number | null, busy: false, again: false, retried: false, shortSince: null as number | null });
  const timer = useRef<number | null>(null);
  const retryTimer = useRef<number | null>(null);
  const alive = useRef(true);

  const soon = useRef((_ms?: number) => {});

  const look = useCallback(async (): Promise<void> => {
    const s = st.current;
    const a = latest.current;
    if (!alive.current || a.kept === null || !a.live || a.grid === null || !a.view || document.visibilityState !== "visible") return;
    if (s.busy) {
      s.again = true;
      return;
    }
    const seen = `${a.termId}|${viewKey(a.view)}`;
    if (seen !== s.seen) {
      s.answered.clear();
      s.retried = false;
    }
    s.seen = seen;
    const retry = (): void => {
      if (s.retried) return;
      s.retried = true;
      // A timer of its own: a small change in between must not use it up at once.
      retryTimer.current = window.setTimeout(() => void look(), KEPT_RETRY_MS);
    };
    const m = a.measure();
    // Not on show (Read mode): there is nothing to look at yet.
    if (m === null || fitDims(m) === null) return;
    const known = Math.abs(a.kept.width - m.visibleWidth) <= 1;
    const short = known && a.kept.height - m.visibleHeight >= KB_MIN_DELTA_PX && !keyboardOpen();
    if (!short) s.shortSince = null;
    else s.shortSince ??= Date.now();
    const wait = s.shortSince === null ? 0 : s.shortSince + KEPT_SHORT_MS - Date.now();
    const stays = short && wait <= 0;
    const dims = keptTake(m, a.grid, {
      resized: s.font !== null && s.font !== a.view.font,
      height: known && !stays ? a.kept.height : 0,
      // The browser's full screen gives height that is gone again after it.
      grow: !document.fullscreenElement,
    });
    if (dims === null) {
      s.font = a.view.font;
      return;
    }
    const grid = gridKey(a.grid);
    if (s.answered.has(grid)) return;
    // Back from another app the keyboard slides away while nothing has the focus.
    if (short && !stays) {
      soon.current(wait);
      return;
    }
    // The phone was turned with the keyboard up: how high the view is without it is seen when it goes.
    if (!known && keyboardOpen()) return;
    s.busy = true;
    try {
      const owner = await a.readOwner();
      const now = latest.current;
      const same = now.termId === a.termId && gridKey(now.grid) === grid && viewKey(now.view) === viewKey(a.view);
      if (!alive.current || !same || now.kept === null || !now.live || document.visibilityState !== "visible") return;
      if (owner === undefined) {
        retry();
        return;
      }
      const cls = ownerClass(owner);
      if (cls !== "web" && cls !== "free") return;
      s.answered.add(grid);
      // A fit pressed with the keyboard up remembered the height above it.
      const better = !known || stays || m.visibleHeight > a.kept.height;
      if (!(await now.take(dims, owner, better ? { width: m.visibleWidth, height: m.visibleHeight } : null))) {
        s.answered.delete(grid);
        retry();
      } else {
        s.font = a.view.font;
        s.retried = false;
      }
    } finally {
      s.busy = false;
      if (s.again) {
        s.again = false;
        soon.current();
      }
    }
  }, []);

  soon.current = (ms = KEPT_SETTLE_MS) => {
    if (!alive.current) return;
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      void look();
    }, ms);
  };

  const fresh = useCallback((): void => {
    st.current.answered.clear();
    st.current.retried = false;
  }, []);

  const { termId, live, owner } = args;
  const kept = args.kept !== null;
  const grid = gridKey(args.grid);
  const view = viewKey(args.view);
  const height = args.view?.height ?? 0;
  useEffect(() => {
    alive.current = true;
    const onShown = (): void => {
      if (document.visibilityState !== "visible") return;
      fresh();
      soon.current();
    };
    document.addEventListener("visibilitychange", onShown);
    return () => {
      alive.current = false;
      document.removeEventListener("visibilitychange", onShown);
      if (timer.current !== null) window.clearTimeout(timer.current);
      timer.current = null;
      if (retryTimer.current !== null) window.clearTimeout(retryTimer.current);
      retryTimer.current = null;
    };
  }, [fresh]);
  // What a connection before this one was answered with says nothing of the grid that is there now.
  useEffect(() => {
    if (live) fresh();
  }, [live, fresh]);
  useEffect(() => {
    st.current.font = null;
  }, [termId]);
  useEffect(() => {
    if (kept && live) soon.current();
  }, [termId, kept, live, grid, view, height, owner]);
  return fresh;
}
