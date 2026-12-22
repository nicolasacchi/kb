// FUTERMFIT — the Fit / Release actions of the desktop panel.
//
// `take-size` comes from an explicit Fit click, from the reader entering or
// leaving full screen in this window, or once from launching the terminal from
// this window; opening, switching, focusing, resizing the window and toggling
// the side panels never do.
//
// The two that are not a click run the same action by themselves once the
// panel's box has settled (`takeGrid`'s automatic take). Outcomes go to the
// panel's status sentence through `say`.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { useConfirm } from "../components/ConfirmProvider";
import { fitWindowDims, type WindowMeasure } from "./fitWindow";
import { ownerClass } from "./gridOwner";
import { releaseGrid, takeGrid, type GridCtx } from "./takeGrid";
import type { Drive } from "./phone/driveApi";

type ConfirmFn = ReturnType<typeof useConfirm>;

export interface GridControlsProps {
  termId: string;
  harness: string;
  /** The viewer id the tap's hello named for this socket (null from an older tap). */
  viewer: string | null;
  /** The row's `grid_owner` (null/absent: free). */
  owner: string | null;
  /** The host's box at the loaded font; null while it cannot be measured. */
  measureWindow: () => WindowMeasure | null;
  say: (message: string) => void;
  /** Runs right before the window is measured (the panel scrolls itself into view). */
  onBeforeFit?: () => void;
  /** The runner's answer to a take (`kb-term`) or a release (null): the owner now. */
  onOwner?: (owner: string | null) => void;
  onTook?: () => void;
  /**
   * The panel is in full screen (native or the maximised overlay). Every change
   * of it, either way, runs the automatic fit; absent, there is none.
   */
  fullscreen?: boolean;
  /**
   * This terminal was launched from this window (the router said so). It is
   * fitted by itself ONCE: when its stream is live for the first time on this
   * mount and the row says it started within OPEN_FIT_FRESH_S. `live` and
   * `startedUnix` are read for that only; a row that is not listed yet is
   * waited for while that first live lasts, and one without a start time, or
   * an old one (the router's state outlives a reload), is never fitted.
   */
  fitOnOpen?: boolean;
  /** The stream is live now. */
  live?: boolean;
  /** The row's `started_unix` (absent or 0: unknown). */
  startedUnix?: number;
  /** Read when the automatic fit is about to run: false on the phone panel and while the stream is not live. */
  canAutoFit?: () => boolean;
  /** The grid the stream shows now: the automatic fit sends no take that would not change it. */
  streamGrid?: () => { cols: number; rows: number } | null;
}

/** The automatic fit waits for the host box to hold still for two frames, at most this long (ms). */
export const AUTO_FIT_SETTLE_MS = 500;
/** A launched terminal is fitted on open only while it is this young (seconds). */
export const OPEN_FIT_FRESH_S = 120;

const FIT_COPY = { title: "Fit the terminal to this window?", confirmLabel: "Fit to window" };

const gridKey = (g: { cols: number; rows: number } | null): string => (g ? `${g.cols}x${g.rows}` : "");

/** The two grid verbs as plain actions, for a host that draws them itself (the desktop More menu). */
export interface GridActions {
  fit: () => Promise<void>;
  release: () => Promise<void>;
  busy: boolean;
  /** The web owns the grid: Release is offered. */
  canRelease: boolean;
}

/**
 * `confirm` comes from the caller: the panel reads the optional confirm host (a phone panel mounts without one
 * and never draws these actions), and a null confirm refuses to take or release the grid rather than acting
 * without asking.
 */
export function useGridActions(props: GridControlsProps, confirmFn: ConfirmFn | null): GridActions {
  const { termId, harness, viewer, owner, say, onOwner, fullscreen, fitOnOpen, live, startedUnix } = props;
  const confirm: ConfirmFn = confirmFn ?? (async () => false);
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  // The size of the last ACCEPTED take, with the grid the stream showed at that
  // moment. The stream follows a take only after its answer, so until the stream
  // moves, this size (not the stream's) is the grid the session has.
  const accepted = useRef<{ termId: string; cols: number; rows: number; streamThen: string } | null>(null);
  const streamRef = useRef(props.streamGrid);
  streamRef.current = props.streamGrid;
  const ctx = useMemo<GridCtx>(
    () => ({
      drive: { termId, harness, viewer, confirm } as Drive,
      owner,
      say,
      owned: onOwner,
      sized: (grid) => {
        accepted.current = { termId, ...grid, streamThen: gridKey(streamRef.current?.() ?? null) };
      },
      refresh: () => void queryClient.invalidateQueries({ queryKey: ["terms"] }),
    }),
    [termId, harness, viewer, confirm, owner, say, onOwner, queryClient],
  );

  // What a deferred run reads: the props and the context of the render that is current THEN.
  const latest = useRef({ props, ctx });
  latest.current = { props, ctx };
  /** The grid the session has now, as far as this window can tell (null: unknown). */
  const gridNow = useCallback((): { cols: number; rows: number } | null => {
    const now = latest.current.props;
    const stream = now.streamGrid?.() ?? null;
    const a = accepted.current;
    if (a === null) return stream;
    // The stream moved since that take (it followed it, or someone else resized): it is the truth again.
    if (a.termId !== now.termId || gridKey(stream) !== a.streamThen) {
      accepted.current = null;
      return stream;
    }
    return { cols: a.cols, rows: a.rows };
  }, []);
  // Looked at on every render, so a stream that moved and came back between two fits is not missed.
  useEffect(() => {
    gridNow();
  });
  // One take at a time. An automatic fit that arrives during one is queued, once.
  const taking = useRef(false);
  const queued = useRef(false);
  const settleFrame = useRef<number | null>(null);
  const alive = useRef(true);

  const cancelAuto = useCallback((): void => {
    queued.current = false;
    if (settleFrame.current === null) return;
    cancelAnimationFrame(settleFrame.current);
    settleFrame.current = null;
  }, []);

  /** The one Fit action. `auto`: not a click (see `takeGrid`). */
  const runFit = useCallback(async (auto: boolean): Promise<void> => {
    const now = latest.current;
    if (auto) {
      if (!alive.current || now.props.canAutoFit?.() === false) return;
      if (taking.current) {
        queued.current = true;
        return;
      }
    }
    now.props.onBeforeFit?.();
    const dims = fitWindowDims(now.props.measureWindow());
    if (dims === null) {
      now.props.say("Cannot measure the window yet.");
      return;
    }
    taking.current = true;
    setBusy(true);
    try {
      const took = await takeGrid(now.ctx, dims, FIT_COPY, auto ? { current: gridNow() } : undefined);
      if (took) now.props.onTook?.();
    } finally {
      taking.current = false;
      if (alive.current) setBusy(false);
      // The box moved again while that take was in flight: one final pass for the box it has now.
      if (queued.current && alive.current) fitWhenSettledRef.current();
    }
  }, [gridNow]);

  /**
   * The automatic fit: run the Fit action once the host box is identical on two
   * consecutive animation frames (or after AUTO_FIT_SETTLE_MS, with the box of
   * that moment). A newer call replaces a pending one: the latest box wins.
   */
  const fitWhenSettled = useCallback((): void => {
    cancelAuto();
    const started = performance.now();
    let last: string | null = null;
    const frame = (): void => {
      const m = latest.current.props.measureWindow();
      const box = m ? `${m.width}x${m.height}` : null;
      if ((box !== null && box === last) || performance.now() - started >= AUTO_FIT_SETTLE_MS) {
        settleFrame.current = null;
        void runFit(true);
        return;
      }
      last = box;
      settleFrame.current = requestAnimationFrame(frame);
    };
    settleFrame.current = requestAnimationFrame(frame);
  }, [cancelAuto, runFit]);
  const fitWhenSettledRef = useRef(fitWhenSettled);
  fitWhenSettledRef.current = fitWhenSettled;

  // Entering or leaving full screen fits the grid to the new box. Not the first
  // render, and not a terminal id change (that one cancels what was pending).
  const seen = useRef({ termId, fullscreen });
  useEffect(() => {
    const was = seen.current;
    seen.current = { termId, fullscreen };
    if (was.termId !== termId) {
      cancelAuto();
      return;
    }
    if (fullscreen === undefined || was.fullscreen === undefined || was.fullscreen === fullscreen) return;
    fitWhenSettled();
  }, [termId, fullscreen, cancelAuto, fitWhenSettled]);

  // A terminal launched from this window is fitted once, in its first live period
  // on this mount: `open` is spent by the fit, by that period ending, and by a
  // row that turns out not to be fresh.
  const open = useRef({ termId, spent: false, wasLive: false });
  useEffect(() => {
    if (open.current.termId !== termId) open.current = { termId, spent: false, wasLive: false };
    const o = open.current;
    if (o.spent || fitOnOpen !== true) return;
    if (live !== true) {
      if (o.wasLive) o.spent = true;
      return;
    }
    o.wasLive = true;
    // The row of a terminal that was just launched may not be listed yet.
    if (startedUnix === undefined) return;
    o.spent = true;
    if (!(startedUnix > 0) || Date.now() / 1000 - startedUnix > OPEN_FIT_FRESH_S) return;
    fitWhenSettled();
  }, [termId, fitOnOpen, live, startedUnix, fitWhenSettled]);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      cancelAuto();
    };
  }, [cancelAuto]);

  const fit = (): Promise<void> => runFit(false);

  const release = async (): Promise<void> => {
    setBusy(true);
    try {
      await releaseGrid(ctx);
    } finally {
      setBusy(false);
    }
  };

  return { fit, release, busy, canRelease: ownerClass(owner) === "web" };
}
