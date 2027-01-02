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
import { fitDims, keptTake, type PhoneMeasure } from "./fitPhone";
import { keyboardOpen } from "./keyboardOpen";

/** The view turns, the keyboard goes and a pinch ends within this; a change starts it over. */
export const KEPT_SETTLE_MS = 300;

/** What the view was when it was last looked at; the width and the ratio in `box`. */
export interface FitView {
  box: string;
  font: number;
}

export interface KeptFitArgs {
  termId: string;
  /** The height at the last fit; null: this phone does not keep the terminal fitted. */
  kept: number | null;
  live: boolean;
  grid: { cols: number; rows: number } | null;
  /** Absent: nothing is known of the view, and nothing is taken. */
  view: FitView | undefined;
  /** The owner as last known: a change is a reason to look again. */
  owner: string | null | undefined;
  measure: () => PhoneMeasure | null;
  /** The owner by a list read made now; undefined when nobody can say. */
  readOwner: () => Promise<string | null | undefined>;
  take: (dims: { cols: number; rows: number }, owner: string | null, height: number) => Promise<void>;
}

const gridKey = (g: { cols: number; rows: number } | null): string => (g ? `${g.cols}x${g.rows}` : "");
const viewKey = (v: FitView | undefined): string => (v ? `${v.box}|${v.font}` : "");

/** Returns what a press on Fit calls: it starts afresh. */
export function useKeptFit(args: KeptFitArgs): () => void {
  const latest = useRef(args);
  latest.current = args;
  const st = useRef({ answered: new Set<string>(), seen: "", font: null as number | null, busy: false, again: false });
  const timer = useRef<number | null>(null);
  const alive = useRef(true);

  const soon = useRef(() => {});

  const look = useCallback(async (): Promise<void> => {
    const s = st.current;
    const a = latest.current;
    if (!alive.current || a.kept === null || !a.live || a.grid === null || !a.view || document.visibilityState !== "visible") return;
    if (s.busy) {
      s.again = true;
      return;
    }
    const seen = `${a.termId}|${viewKey(a.view)}`;
    if (seen !== s.seen) s.answered.clear();
    s.seen = seen;
    const m = a.measure();
    // Not on show (Read mode): there is nothing to look at yet.
    if (m === null || fitDims(m) === null) return;
    const dims = keptTake(m, a.grid, { resized: s.font !== null && s.font !== a.view.font, keyboard: keyboardOpen(), height: a.kept });
    if (dims === null) {
      s.font = a.view.font;
      return;
    }
    const grid = gridKey(a.grid);
    if (s.answered.has(grid)) return;
    s.busy = true;
    try {
      const owner = await a.readOwner();
      const now = latest.current;
      const same = now.termId === a.termId && gridKey(now.grid) === grid && viewKey(now.view) === viewKey(a.view);
      if (!alive.current || !same || now.kept === null || !now.live || document.visibilityState !== "visible") return;
      const cls = ownerClass(owner);
      if (owner === undefined || (cls !== "web" && cls !== "free")) return;
      s.answered.add(grid);
      s.font = a.view.font;
      await now.take(dims, owner, Math.max(m.visibleHeight, keyboardOpen() ? a.kept : 0));
    } finally {
      s.busy = false;
      if (s.again) {
        s.again = false;
        soon.current();
      }
    }
  }, []);

  soon.current = () => {
    if (!alive.current) return;
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      void look();
    }, KEPT_SETTLE_MS);
  };

  const fresh = useCallback((): void => st.current.answered.clear(), []);

  const { termId, live, owner } = args;
  const kept = args.kept !== null;
  const grid = gridKey(args.grid);
  const view = viewKey(args.view);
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
  }, [termId, kept, live, grid, view, owner]);
  return fresh;
}
