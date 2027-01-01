// FUTERMFIT — the Fit / Release actions of the desktop panel.
//
// `take-size` comes from an explicit Fit click or a text-size step; from the
// reader entering or leaving full screen in this window (and closing from it);
// once from launching the terminal from this window; and, while the web owns
// the grid or nobody does, from the reader resizing the window, opening,
// closing or shrinking the side panels, opening, closing, swapping or resizing
// the pane beside this one, and once when a terminal is opened or
// switched to in this window. Focusing a terminal never takes the grid, a
// reconnect does not, and nothing that merely moves the view (a banner, the
// find bar, the status chip) does.
//
// All but the two clicks run the same action by themselves once the panel's
// box has settled (`takeGrid`'s automatic take). Outcomes go to the panel's
// status sentence through `say`, except those of a take that only follows the
// window, which are never said.
//
// Every plan is made at the text size of `termFont.ts`. A step of that size is
// the reader's own click, with the Fit click's rules (it asks where Fit asks):
// the readout moves at once, ONE take goes out FONT_STEP_MS after the last
// click, planned at the size stepped to, and that size is stored only once the
// take was accepted (or none was needed); refused or failed, the readout goes
// back. A size stored by another tab moves the readout and takes nothing. Two
// terminals side by side share the size and both say it: the other one follows the
// step (`layoutSignal.ts`), by the rules of following.
//
// Two windows that show one terminal never fight: every cause above is this
// window's own (a gesture, a first live), and a grid that another window set
// reaches this one as a stream resize, which is not a cause. A size that another
// BROWSER chose (a phone, another computer) is not followed away from it either
// while that browser has the terminal open (`gridOwner.ts`, "elsewhere"); once
// it is gone, this window follows its own size again, once, if it is on screen.
//
// An UNKNOWN owner is not a free grid (`takeGrid.ts`). The owner is known when
// the caller's list row vouches for the live grid, or when the stream shows
// the very grid this window's last accepted take set (the runner named its
// owner then). Otherwise a fit the reader asked for (full screen, a launch)
// WAITS, asks for one list refresh, and runs when the owner is known; after
// OWNER_WAIT_MS it is dropped, in silence. A click on an unknown owner asks
// first.
//
// A take that only follows must be SURE whose grid it takes: an owner can
// change with no sign in this window (the web released, a local attach took
// the same size: no resize, no row that disagrees). So when following would
// really send a take (the plan differs from the grid the session has), and
// only then, the terminal list is read again first (one read per gesture,
// shared with one already in flight; none when the list was read after the
// gesture), the box is measured again, and the owner of THAT row decides, not
// this window's own last take. A read that fails, or does not answer within
// OWNER_WAIT_MS, or a row that cannot vouch for the grid (another size, or a
// terminal that did not answer that read: a stale row, or a held one that shows
// what it said before): nothing is sent, in silence, and a later read that is
// clear sends nothing either. No gesture, no read, no take.
//
// The grid FOLLOWS the window by cause, never by "the host box changed": the
// window's own `resize` event and the reader's layout gestures
// (`layoutSignal.ts`) are the only two. A resize is acted on once the box has
// been the same for WINDOW_SETTLE_MS after the last event (a drag sends many:
// one take at the end, none during); a panel toggle once the box has moved and
// then held still for two frames. Following never takes a grid from a local attach or from
// another kind of owner, and it says nothing, whatever comes of it; it never runs on
// the phone panel, while the stream is not live, or while the document is
// hidden (a background tab does not take the grid, and nothing is made up for
// when it is shown again); in full screen the side panels are not a cause.
//
// "Hide bar" (`barHide.ts`), switched on or off in full screen, changes the box like entering does and is
// fitted by the same rule, once. The bar coming over the text and going again changes no box, so no grid.
//
// The terminal of a page that another one covers in full screen is out of sight: nothing is sent for it, and
// what would have been is looked at once when it is on screen again. It keeps its own box meanwhile, so that
// is one take when the box is another one by then (or it was full screen itself), and none otherwise.
//
// Closing the panel from full screen is a leave like any other: `leaveThen`
// holds the close until the leaving take has been SENT (never until it is
// answered), so whether the page's grid is handed back does not depend on
// which of the two is faster. Nothing here outlives the panel but that one
// request: after an unmount no sentence is said and no state is set. An
// unmount that is not a close (a navigation, another terminal id, a breakpoint
// switch) cannot wait for the inline box to be laid out, so it sends nothing.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { useConfirm } from "../components/ConfirmProvider";
import { fitWindowDims, type WindowMeasure } from "./fitWindow";
import { ownerClass, trustedOwner, webOwns } from "./gridOwner";
import { announceLayout, onLayout } from "./layoutSignal";
import { keyboardOpen, sampleKeyboardBaseline } from "./phone/keyboardOpen";
import { releaseGrid, takeGrid, type AutoTake, type GridCtx } from "./takeGrid";
import { TERM_FONT_DEFAULT, TERM_FONT_MAX, TERM_FONT_MIN, readTermFont, stepTermFont, useTermFont, writeTermFont } from "./termFont";
import type { Drive } from "./phone/driveApi";
import type { TermRow } from "../api/terms";
import { isHeldTerm } from "./useTerms";

type ConfirmFn = ReturnType<typeof useConfirm>;

export interface GridControlsProps {
  termId: string;
  harness: string;
  /** The viewer id the tap's hello named for this socket (null from an older tap). */
  viewer: string | null;
  /** The grid's owner as the list can vouch for it: null is free, undefined is unknown. */
  owner: string | null | undefined;
  /**
   * The host's box and the cell at `font` px (absent: the stored text size);
   * null while it cannot be measured.
   */
  measureWindow: (font?: number) => WindowMeasure | null;
  say: (message: string) => void;
  /** Runs right before the window is measured (the panel scrolls itself into view). */
  onBeforeFit?: () => void;
  /** The runner's answer to a take (`kb-term`) or a release (null): the owner now. */
  onOwner?: (owner: string | null) => void;
  /**
   * The panel is in full screen, and the box has its size (`useFullscreen`'s
   * `settled`). Every change of it, either way, runs the automatic fit. Absent, the panel has no
   * automatic fit at all: neither this one nor the one that follows the window.
   */
  fullscreen?: boolean;
  /** "Hide bar" is on. Its change while the panel is in full screen runs the automatic fit, like entering. */
  barHidden?: boolean;
  /** Another terminal of the page covers this one in full screen: nothing is sent until it is seen again. */
  covered?: boolean;
  /**
   * This terminal was launched from this window (the router said so). Its
   * first fit (see `useGridActions`) is the reader's own, so it outranks a
   * local attach: when the row says it started within OPEN_FIT_FRESH_S. A row
   * that is not listed yet is waited for while that first live lasts; one
   * without a start time, or an old one (the router's state outlives a
   * reload), is fitted like any terminal that is opened.
   */
  fitOnOpen?: boolean;
  /** The stream is live now. */
  live?: boolean;
  /** The row's `started_unix` (absent or 0: unknown). */
  startedUnix?: number;
  /**
   * Read when an AUTOMATIC fit is about to run: false on the phone panel, while
   * the stream is not live, and while the terminal's box is not its own (the
   * reader window holds it). The reader's own clicks (Fit, a text-size step)
   * do not read it: they need a live stream and the desktop panel, nothing else.
   */
  canAutoFit?: () => boolean;
  /** This is the phone panel: it has no text-size step. */
  phone?: boolean;
  /** The grid the stream shows now: the automatic fit sends no take that would not change it. */
  streamGrid?: () => { cols: number; rows: number } | null;
}

/** The automatic fit waits for the host box to hold still for two frames, at most this long (ms). */
export const AUTO_FIT_SETTLE_MS = 500;
/** A window resize is followed once the host box has been the same for this long (ms) after the last event. */
export const WINDOW_SETTLE_MS = 250;
/** A text-size step sends its take this long (ms) after the last click. */
export const FONT_STEP_MS = 250;
/** An automatic fit waits this long (ms) for the grid's owner to be known, then is dropped. */
export const OWNER_WAIT_MS = 3000;
/** A close from full screen waits this long (ms) for full screen to report that it is off before it measures. */
export const CLOSE_EXIT_WAIT_MS = 1500;
/** A close from full screen waits this long (ms) for the answer of a take in flight before it sends its own. */
export const CLOSE_TAKE_WAIT_MS = 2000;
/** A launched terminal is fitted on open only while it is this young (seconds). */
export const OPEN_FIT_FRESH_S = 120;

const FIT_COPY = { title: "Fit the terminal to this window?", confirmLabel: "Fit to window" };
const FONT_COPY = { title: "Change the terminal's text size?", confirmLabel: "Change text size" };

const gridKey = (g: { cols: number; rows: number } | null): string => (g ? `${g.cols}x${g.rows}` : "");

/** The terminal list's query (`useTerms.ts`): where a grid's owner is read from. */
const TERMS_QUERY = ["terms"] as const;

/**
 * Why an automatic fit runs. `owner`: the reader asked for this box (full
 * screen, a launch), so a local attach is outranked and another owner is named.
 * `follow`: the grid follows the window, only where the web owns it or nobody
 * does. Two that meet (one pending, one queued) run as `owner`.
 */
type AutoMode = "owner" | "follow";
const stronger = (a: AutoMode | null, b: AutoMode): AutoMode => (a === "owner" ? a : b);

/** An automatic fit that waits for the box to settle. */
interface PendingFit {
  mode: AutoMode;
  /** The box before the gesture, for a fit that runs only when the gesture moved the box. */
  from?: string | null;
  /** It runs even when the box does not move: it never depended on that, or a fit that had to run gave way to it. */
  owed: boolean;
}

/** The two grid verbs as plain actions, for a host that draws them itself (the desktop More menu). */
export interface GridActions {
  fit: () => Promise<void>;
  release: () => Promise<void>;
  busy: boolean;
  /** The web owns the grid: Release is offered. */
  canRelease: boolean;
  /**
   * For a close while full screen is on, called right after full screen was
   * asked to exit: `done` runs once the leaving take has been sent (its answer
   * is not waited for) or once it is known that none will be. Synchronously
   * when the automatic take is not allowed now (not live, the phone panel,
   * another kind of owner); else after full screen reports off and the inline
   * box held still for two frames (the automatic fit's rule), and after the
   * answer of a take that was in flight. Never when the panel unmounts first.
   */
  leaveThen: (done: () => void) => void;
  /**
   * The terminal's text size (`termFont.ts`): `px` is the readout (the size
   * stepped to while its take is on its way, else the stored one). Both `can*`
   * are false while the stream is not live and on the phone panel.
   */
  font: {
    px: number;
    canSmaller: boolean;
    canLarger: boolean;
    isDefault: boolean;
    step(dir: 1 | -1): void;
    reset(): void;
  };
}

/**
 * `confirm` comes from the caller: the panel reads the optional confirm host (a phone panel mounts without one
 * and never draws these actions), and a null confirm refuses to take or release the grid rather than acting
 * without asking.
 */
export function useGridActions(props: GridControlsProps, confirmFn: ConfirmFn | null): GridActions {
  const { termId, harness, viewer, owner, say, onOwner, fullscreen, barHidden, fitOnOpen, live, startedUnix } = props;
  const covered = props.covered === true;
  const confirm: ConfirmFn = confirmFn ?? (async () => false);
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  // The size of the last ACCEPTED take, with the grid the stream showed at that
  // moment. The stream follows a take only after its answer, so until the stream
  // moves, this size (not the stream's) is the grid the session has.
  const accepted = useRef<{ termId: string; cols: number; rows: number; streamThen: string } | null>(null);
  const streamRef = useRef(props.streamGrid);
  streamRef.current = props.streamGrid;
  // False once the panel is gone: an answer that arrives then says and sets nothing.
  const alive = useRef(true);
  // The grid this window's last accepted take set, with the owner the runner named for it: the grid
  // the stream showed when the take was accepted, and whether the stream has shown the take's grid since.
  const mine = useRef<{ termId: string; cols: number; rows: number; owner: string | null | undefined; streamThen: string; shown: boolean } | null>(null);
  const ctx = useMemo<GridCtx>(
    () => ({
      drive: { termId, harness, viewer, confirm } as Drive,
      owner,
      say: (message) => {
        if (alive.current) say(message);
      },
      owned: (next) => {
        if (mine.current?.termId === termId) mine.current.owner = next;
        if (alive.current) onOwner?.(next);
      },
      sized: (grid) => {
        const streamThen = gridKey(streamRef.current?.() ?? null);
        accepted.current = { termId, ...grid, streamThen };
        mine.current = { termId, ...grid, owner: undefined, streamThen, shown: false };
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
  /**
   * Our own take, while it still says something about the stream's grid: it is
   * forgotten once the stream has moved to a grid that is neither the one from
   * before the take nor the take's own (somebody else resized the session: a
   * grid of the same size later is not ours).
   */
  const mineNow = useCallback((): { owner: string | null | undefined; shown: boolean } | null => {
    const now = latest.current.props;
    const m = mine.current;
    if (m === null) return null;
    const stream = gridKey(now.streamGrid?.() ?? null);
    if (m.termId === now.termId && stream === gridKey(m)) m.shown = true;
    else if (m.termId !== now.termId || m.shown || stream !== m.streamThen) mine.current = null;
    return mine.current;
  }, []);
  /** The grid's owner now: what the caller vouches for, else the owner of our own take while the stream shows its grid. */
  const ownerNow = useCallback((): string | null | undefined => {
    const m = mineNow();
    const known = latest.current.props.owner;
    if (known !== undefined) return known;
    return m !== null && m.shown ? m.owner : undefined;
  }, [mineNow]);
  /** The props and the take context of this moment, with the owner as far as it is known. */
  const nowWithOwner = useCallback(
    (): { props: GridControlsProps; ctx: GridCtx } => ({ props: latest.current.props, ctx: { ...latest.current.ctx, owner: ownerNow() } }),
    [ownerNow],
  );
  /**
   * The owner a following take may act on: the one the list itself names, for the grid the stream shows
   * or, until the stream has followed it, the one our last take set. Undefined when the list cannot say,
   * or the terminal did not answer the last read.
   */
  const listedOwner = useCallback((): string | null | undefined => {
    const { termId: id, streamGrid } = latest.current.props;
    if (isHeldTerm(queryClient, id)) return undefined;
    const row = queryClient.getQueryData<TermRow[]>(TERMS_QUERY)?.find((r) => r.id === id);
    const who = trustedOwner(row, streamGrid?.() ?? null);
    return who === undefined ? trustedOwner(row, gridNow()) : who;
  }, [gridNow, queryClient]);
  // When the reader's last following gesture happened (ms), and the list read its take waits for.
  const followSince = useRef(0);
  const reading = useRef<{ cap: number } | null>(null);
  const stopReading = useCallback((): void => {
    if (reading.current !== null) window.clearTimeout(reading.current.cap);
    reading.current = null;
  }, []);
  // An automatic fit that found the owner unknown: its mode, and the timer that drops it.
  const awaited = useRef<AutoMode | null>(null);
  const awaitTimer = useRef<number | null>(null);
  const stopAwaiting = useCallback((): void => {
    awaited.current = null;
    if (awaitTimer.current !== null) window.clearTimeout(awaitTimer.current);
    awaitTimer.current = null;
  }, []);
  // Looked at on every render: a stream that moved and came back between two fits is not missed
  // (neither for the grid the session has nor for the take we remember), and a fit that was
  // waiting for the owner runs as soon as the owner is known.
  useEffect(() => {
    gridNow();
    const who = ownerNow();
    const mode = awaited.current;
    if (mode === null || who === undefined) return;
    stopAwaiting();
    fitWhenSettledRef.current(mode);
  });
  // One take at a time. An automatic fit that arrives during one is queued, once.
  const taking = useRef(false);
  const queued = useRef<AutoMode | null>(null);
  // The automatic fit that is waiting for the box to settle, and its frame or timer.
  const settleFrame = useRef<number | null>(null);
  const settleTimer = useRef<number | null>(null);
  const pending = useRef<PendingFit | null>(null);
  // The take in flight (its answer), and a close that is waiting to send the leaving take.
  const inFlight = useRef<Promise<unknown> | null>(null);
  const closing = useRef(false);
  // The text size: what is stored, and the size the reader stepped to whose take is not settled yet.
  const stored = useTermFont();
  const [stepped, setStepped] = useState<number | null>(null);
  const wanted = useRef<number | null>(null);
  const fontTimer = useRef<number | null>(null);
  const fontQueued = useRef(false);

  /** Drop the automatic fit that is waiting to settle (not one that is queued behind a take). */
  const cancelPending = useCallback((): void => {
    pending.current = null;
    if (settleFrame.current !== null) cancelAnimationFrame(settleFrame.current);
    settleFrame.current = null;
    if (settleTimer.current !== null) window.clearTimeout(settleTimer.current);
    settleTimer.current = null;
  }, []);
  const cancelAuto = useCallback((): void => {
    queued.current = null;
    stopAwaiting();
    stopReading();
    cancelPending();
  }, [cancelPending, stopAwaiting, stopReading]);

  /** Send one take and hold the others back until it is answered. True when the runner accepted it. */
  const send = useCallback(
    async (now: { props: GridControlsProps; ctx: GridCtx }, dims: { cols: number; rows: number }, copy: typeof FIT_COPY, auto?: AutoTake): Promise<boolean> => {
      taking.current = true;
      setBusy(true);
      const take = takeGrid(now.ctx, dims, copy, auto);
      inFlight.current = take;
      try {
        return await take;
      } finally {
        if (inFlight.current === take) inFlight.current = null;
        taking.current = false;
        if (alive.current) {
          setBusy(false);
          if (fontQueued.current) {
            // The reader stepped the text size meanwhile: that take is the one final pass.
            fontQueued.current = false;
            queued.current = null;
            void applyFontRef.current();
          } else {
            // The box moved again while that take was in flight: one final pass for the box it has now.
            const again = queued.current;
            queued.current = null;
            if (again) fitWhenSettledRef.current(again);
          }
        }
      }
    },
    [],
  );

  /** An automatic fit that was due while another terminal covered this one: it runs once this one is seen again. */
  const missed = useRef<AutoMode | null>(null);

  /** The one Fit action. `auto`: not a click (see `takeGrid`), and why. */
  const runFit = useCallback(async (auto: AutoMode | null): Promise<void> => {
    const now = latest.current;
    if (auto) {
      if (!alive.current || closing.current) return;
      if (now.props.covered === true) {
        missed.current = stronger(missed.current, auto);
        return;
      }
      if (now.props.canAutoFit?.() === false) return;
      if (auto === "follow" && document.visibilityState !== "visible") return;
      if (taking.current) {
        queued.current = stronger(queued.current, auto);
        return;
      }
      if (auto === "owner" && ownerNow() === undefined) {
        // Nobody can say whose grid this is: wait for the list (one refresh), for a bounded time.
        const first = awaited.current === null;
        awaited.current = "owner";
        if (first) {
          now.ctx.refresh();
          awaitTimer.current = window.setTimeout(stopAwaiting, OWNER_WAIT_MS);
        }
        return;
      }
    }
    // Following the window measures the box where it is: the page is not scrolled for a resize.
    if (auto !== "follow") now.props.onBeforeFit?.();
    const dims = fitWindowDims(now.props.measureWindow());
    if (dims === null) {
      if (auto !== "follow") now.props.say("Cannot measure the window yet.");
      return;
    }
    const at = nowWithOwner();
    if (auto === "follow") {
      const has = gridNow();
      // Nothing to send: nothing to read.
      if (has !== null && has.cols === dims.cols && has.rows === dims.rows) return;
      // A take would go out: the owner must be the one of a row read after the gesture.
      if ((queryClient.getQueryState(TERMS_QUERY)?.dataUpdatedAt ?? 0) < followSince.current) {
        if (reading.current !== null) return;
        const mark = { cap: 0 };
        const end = (): void => {
          if (reading.current !== mark) return;
          stopReading();
          // The box is measured again; a list that still is not newer than the gesture (the read failed) ends it.
          const read = queryClient.getQueryState(TERMS_QUERY)?.dataUpdatedAt ?? 0;
          if (!alive.current || read < followSince.current) return;
          // A newer gesture is already waiting for its own box: it finds the list read, and runs
          // this fit too should it move nothing itself.
          if (pending.current === null) fitWhenSettledRef.current("follow");
          else pending.current.owed = true;
        };
        // No answer in time: nothing is sent.
        mark.cap = window.setTimeout(stopReading, OWNER_WAIT_MS);
        reading.current = mark;
        void queryClient.refetchQueries({ queryKey: TERMS_QUERY }, { cancelRefetch: false }).then(end, end);
        return;
      }
      // The row that was just read cannot vouch for this grid either: it is not ours to take.
      const who = listedOwner();
      if (who === undefined) return;
      at.ctx.owner = who;
    }
    await send(at, dims, FIT_COPY, auto ? { current: gridNow(), follow: auto === "follow" } : undefined);
  }, [gridNow, listedOwner, nowWithOwner, ownerNow, queryClient, send, stopAwaiting, stopReading]);

  /**
   * The text-size step's take: planned at the size stepped to, with the click's
   * rules. That size is stored when the take was accepted or the grid already
   * has it; else the readout goes back to the stored one.
   */
  const applyFont = useCallback(async (): Promise<void> => {
    fontTimer.current = null;
    const want = wanted.current;
    if (want === null || !alive.current) return;
    const back = (): void => {
      if (wanted.current !== want) return;
      wanted.current = null;
      if (alive.current) setStepped(null);
    };
    const now = latest.current;
    if (now.props.live !== true || now.props.phone === true) return back();
    // One take at a time: this one runs when the one in flight is answered.
    if (taking.current) {
      fontQueued.current = true;
      return;
    }
    // An automatic fit that was waiting would plan at the size this step leaves.
    cancelAuto();
    now.props.onBeforeFit?.();
    const dims = fitWindowDims(now.props.measureWindow(want));
    if (dims === null) {
      now.props.say("Cannot measure the window yet.");
      return back();
    }
    const has = gridNow();
    const ok = (has !== null && has.cols === dims.cols && has.rows === dims.rows) || (await send(nowWithOwner(), dims, FONT_COPY));
    if (ok) {
      writeTermFont(want);
      // This grid has the size already: the other terminal of the page follows.
      announceLayout("text-size");
    }
    back();
  }, [cancelAuto, gridNow, nowWithOwner, send]);
  const applyFontRef = useRef(applyFont);
  applyFontRef.current = applyFont;

  const hostBox = useCallback((): string | null => {
    const m = latest.current.props.measureWindow();
    return m ? `${m.width}x${m.height}` : null;
  }, []);

  /**
   * The automatic fit: run the Fit action once the host box is identical on two
   * consecutive animation frames (or after AUTO_FIT_SETTLE_MS, with the box of
   * that moment). A newer call replaces a pending one: the latest box wins, and
   * the stronger of the two modes. `from` is the box before a gesture whose
   * effect on the layout may come some frames later (a panel that mounts its
   * content first): a box that still equals it has not moved yet. If it never
   * moves, the gesture changed nothing this grid could follow, and a fit that
   * only follows is dropped (the grid may be another window's by now), unless
   * it replaced one that had to run: that one is `owed` and runs then.
   */
  const fitWhenSettled = useCallback(
    (cause: AutoMode = "owner", from?: string | null): void => {
      // A close is measuring for its own take: no other automatic fit starts meanwhile.
      if (closing.current) return;
      const was = pending.current;
      const mode = stronger(was?.mode ?? null, cause);
      const fit: PendingFit = { mode, from, owed: from === undefined || (was !== null && (was.owed || hostBox() !== was.from)) };
      cancelPending();
      pending.current = fit;
      const started = performance.now();
      let last: string | null = null;
      const frame = (): void => {
        const box = hostBox();
        const moved = from === undefined || box !== from;
        const still = box !== null && box === last && moved;
        if (still || performance.now() - started >= AUTO_FIT_SETTLE_MS) {
          settleFrame.current = null;
          pending.current = null;
          if (moved || fit.owed) void runFit(mode);
          return;
        }
        last = box;
        settleFrame.current = requestAnimationFrame(frame);
      };
      settleFrame.current = requestAnimationFrame(frame);
    },
    [cancelPending, hostBox, runFit],
  );
  const fitWhenSettledRef = useRef(fitWhenSettled);
  fitWhenSettledRef.current = fitWhenSettled;

  // The grid follows the window: the window's `resize` event and the reader's layout gestures.
  const follows = fullscreen !== undefined;
  useEffect(() => {
    if (!follows) return;
    // The soft keyboard is told by the page being shorter than it was: the height to compare with is
    // read now, with the keyboard down, not in the first resize the keyboard itself causes.
    sampleKeyboardBaseline();
    // Another terminal fills the window: this one is out of sight. Its box is compared when it is seen again.
    const hiddenBehind = (): boolean => latest.current.props.covered === true;
    const may = (): boolean =>
      !hiddenBehind() &&
      alive.current && !closing.current && document.visibilityState === "visible" && latest.current.props.canAutoFit?.() !== false;
    const onResize = (): void => {
      if (!may()) return;
      // A touch device's soft keyboard resizes the page: that is not the reader resizing the window.
      if (window.matchMedia?.("(pointer: coarse)").matches === true && keyboardOpen()) return;
      // A fit the reader asked for is already waiting for this box: it measures it when it has settled.
      if (pending.current?.mode === "owner") return;
      followSince.current = Date.now();
      cancelPending();
      pending.current = { mode: "follow", owed: true };
      let box = hostBox();
      const check = (): void => {
        if (hiddenBehind()) return cancelPending();
        const now = hostBox();
        if (now !== box) {
          // The box moved without an event (a layout still settling): the wait starts over.
          box = now;
          settleTimer.current = window.setTimeout(check, WINDOW_SETTLE_MS);
          return;
        }
        settleTimer.current = null;
        pending.current = null;
        void runFit("follow");
      };
      settleTimer.current = window.setTimeout(check, WINDOW_SETTLE_MS);
    };
    // The side panels are not on screen in full screen: toggling them there moves nothing. A side panel
    // moves the box some frames after the click, or not at all; the reader window leaving full screen
    // has given the box back already, and the window may have been resized under it meanwhile. A pane
    // that was opened, closed or resized beside this one has moved the box already too, and so has the dragged
    // edge of the left column. The reader gives the
    // box back in full screen as well: a fit that was due while it had it is made up for here.
    const stopLayout = onLayout((cause, about) => {
      if (about !== undefined && about !== latest.current.props.termId) return;
      // The size of the text is the one thing its box does not show.
      if (hiddenBehind() && cause === "text-size") missed.current = stronger(missed.current, "follow");
      if (!may() || (latest.current.props.fullscreen === true && cause !== "reader")) return;
      followSince.current = Date.now();
      if (cause === "reader" || cause === "panes" || cause === "text-size" || cause === "left-edge") fitWhenSettledRef.current("follow");
      else fitWhenSettledRef.current("follow", hostBox());
    });
    // A tab that goes to the background drops what was waiting: nothing is taken behind the reader's back,
    // and nothing is made up for when the tab is shown again.
    const onVisibility = (): void => {
      if (document.visibilityState === "visible") return;
      if (pending.current?.mode === "follow") cancelPending();
      stopReading();
    };
    window.addEventListener("resize", onResize);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("resize", onResize);
      document.removeEventListener("visibilitychange", onVisibility);
      stopLayout();
    };
  }, [follows, cancelPending, hostBox, runFit, stopReading]);

  // The other browser that held the size is gone (the list says so): what this window did not follow
  // meanwhile, it follows now. The row that said it is the one the take acts on.
  const elsewhere = useRef({ termId, was: false });
  useEffect(() => {
    if (owner === undefined) return;
    const was = elsewhere.current.termId === termId && elsewhere.current.was;
    elsewhere.current = { termId, was: ownerClass(owner) === "elsewhere" };
    if (was && ownerClass(owner) === "web" && follows && live === true && latest.current.props.fullscreen !== true) {
      fitWhenSettledRef.current("follow");
    }
  }, [termId, owner, follows, live]);

  // Entering or leaving full screen fits the grid to the new box. Not the first
  // render, and not a terminal id change (that one cancels what was pending). `seen` is what it was when this
  // terminal was last in sight, `under` the box it had when another one covered it.
  const seen = useRef({ termId, fullscreen });
  const under = useRef<{ box: string | null } | null>(null);
  useEffect(() => {
    const was = seen.current;
    if (was.termId !== termId) {
      seen.current = { termId, fullscreen };
      under.current = covered ? { box: hostBox() } : null;
      missed.current = null;
      cancelAuto();
      return;
    }
    if (covered) {
      under.current ??= { box: hostBox() };
      return;
    }
    const before = under.current;
    const due = missed.current;
    under.current = null;
    missed.current = null;
    seen.current = { termId, fullscreen };
    if (fullscreen !== undefined && was.fullscreen !== undefined && was.fullscreen !== fullscreen) {
      // Not while a close is sending the leaving take itself (`fitWhenSettled` declines then).
      fitWhenSettled();
      return;
    }
    if (before === null || !follows) return;
    followSince.current = Date.now();
    if (due !== null) fitWhenSettled(due);
    else fitWhenSettled("follow", before.box);
  }, [termId, fullscreen, covered, follows, cancelAuto, fitWhenSettled, hostBox]);

  // The title bar was hidden or brought back for good, in full screen: the box is another one. Together with an
  // entering or a leaving it is that one's fit.
  const barWas = useRef({ termId, fullscreen, barHidden });
  useEffect(() => {
    const was = barWas.current;
    barWas.current = { termId, fullscreen, barHidden };
    if (was.termId === termId && was.fullscreen === true && fullscreen === true && was.barHidden !== barHidden) fitWhenSettled();
  }, [termId, fullscreen, barHidden, fitWhenSettled]);

  // The first time a terminal is live after it was opened or switched to in this
  // window, the grid is fitted ONCE: it follows the window (a grid the web owns
  // or nobody does, in silence), or, for a terminal launched from this window
  // and really new, as the reader's own fit. `open` is spent by that fit and by
  // the first live period ending, so a reconnect on the same mount fits nothing.
  // After a terminal id change on the same mount, `stale` holds it back until
  // the previous terminal's stream is gone.
  //
  // "Opened" is each time the panel is shown: a terminal that was kept open while the reader looked at
  // another one is live already when it comes back, and follows this window once more. A panel whose
  // effects run again (React's development check, a hidden tree shown again) starts over as well.
  const open = useRef({ termId, spent: false, wasLive: false, stale: false });
  // Before the effect that reads them both.
  useEffect(() => {
    alive.current = true;
    open.current = { termId: latest.current.props.termId, spent: false, wasLive: false, stale: false };
    return () => {
      alive.current = false;
      cancelAuto();
      if (fontTimer.current !== null) window.clearTimeout(fontTimer.current);
      fontTimer.current = null;
      // A step whose take was never sent is not the size the terminal has.
      wanted.current = null;
      fontQueued.current = false;
      setStepped(null);
    };
  }, [cancelAuto]);
  useEffect(() => {
    if (open.current.termId !== termId) open.current = { termId, spent: false, wasLive: false, stale: live === true };
    const o = open.current;
    if (o.spent || !follows) return;
    if (live !== true) {
      o.stale = false;
      if (o.wasLive) o.spent = true;
      return;
    }
    // Under the other one's full screen it was not opened for anybody to see yet.
    if (o.stale || covered) return;
    o.wasLive = true;
    let mode: AutoMode = "follow";
    if (fitOnOpen === true) {
      // The row of a terminal that was just launched may not be listed yet.
      if (startedUnix === undefined) return;
      if (startedUnix > 0 && Date.now() / 1000 - startedUnix <= OPEN_FIT_FRESH_S) mode = "owner";
    }
    o.spent = true;
    const go = (): void => {
      const now = latest.current.props;
      if (!alive.current || now.termId !== termId || now.live !== true) return;
      // The first live is this window's gesture too: the list row is older than it.
      if (mode === "follow") followSince.current = Date.now();
      fitWhenSettledRef.current(mode);
    };
    // The cell is the loaded font's: a face still on its way would plan another grid.
    const fonts = typeof document === "undefined" ? undefined : document.fonts;
    if (fonts && fonts.status === "loading") void fonts.ready.then(go, go);
    else go();
  }, [termId, follows, fitOnOpen, live, startedUnix, covered]);

  const px = stepped ?? stored;
  const canStep = live === true && props.phone !== true;
  /** The reader's step to `next`: the readout now, the take once the clicks have stopped. */
  const stepTo = useCallback((next: number): void => {
    const now = latest.current.props;
    if (now.live !== true || now.phone === true) return;
    const base = wanted.current ?? readTermFont();
    if (next === base) return;
    if (fontTimer.current !== null) window.clearTimeout(fontTimer.current);
    fontTimer.current = null;
    // Back at the stored size with nothing on its way: there is nothing to take.
    if (next === readTermFont() && !taking.current) {
      wanted.current = null;
      setStepped(null);
      return;
    }
    wanted.current = next;
    setStepped(next);
    fontTimer.current = window.setTimeout(() => void applyFontRef.current(), FONT_STEP_MS);
  }, []);
  const font = useMemo(
    () => ({
      px,
      canSmaller: canStep && px > TERM_FONT_MIN,
      canLarger: canStep && px < TERM_FONT_MAX,
      isDefault: px === TERM_FONT_DEFAULT,
      step: (dir: 1 | -1): void => stepTo(stepTermFont(wanted.current ?? readTermFont(), dir)),
      reset: (): void => stepTo(TERM_FONT_DEFAULT),
    }),
    [px, canStep, stepTo],
  );

  const leaveThen = useCallback(
    (done: () => void): void => {
      // An owner nobody can vouch for is not ours to take from, like an owner of another class.
      const allowed = (): boolean => {
        const who = ownerNow();
        return alive.current && latest.current.props.canAutoFit?.() !== false && who !== undefined && ownerClass(who) !== "other";
      };
      if (closing.current) return;
      if (!allowed()) {
        done();
        return;
      }
      closing.current = true;
      cancelAuto();
      const forTerm = latest.current.props.termId;
      const finish = (): void => {
        closing.current = false;
        done();
      };
      /**
       * The leaving take, sent and not awaited: the request is on its way when this returns.
       * `unanswered`: a take is still out, so nobody knows the grid the session has: the leaving
       * take is sent whatever the stream shows (it shows the grid from before that take).
       */
      const send = (unanswered: boolean): void => {
        const now = nowWithOwner();
        if (!alive.current) return;
        if (now.props.termId !== forTerm || !allowed()) return finish();
        now.props.onBeforeFit?.();
        const dims = fitWindowDims(now.props.measureWindow());
        if (dims !== null) void takeGrid(now.ctx, dims, FIT_COPY, { current: unanswered ? null : gridNow() });
        finish();
      };
      const asked = performance.now();
      let started: number | null = null;
      let last: string | null = null;
      const frame = (): void => {
        // The panel went away by itself: nothing to close, nothing to send.
        if (!alive.current) return;
        const now = latest.current.props;
        if (started === null) {
          // The box starts to move only when full screen is really off (the native exit is not immediate).
          if (now.fullscreen === true && performance.now() - asked < CLOSE_EXIT_WAIT_MS) {
            requestAnimationFrame(frame);
            return;
          }
          started = performance.now();
        }
        const m = now.measureWindow();
        const box = m ? `${m.width}x${m.height}` : null;
        if ((box === null || box !== last) && performance.now() - started < AUTO_FIT_SETTLE_MS) {
          last = box;
          requestAnimationFrame(frame);
          return;
        }
        // One take at a time: the one in flight is answered first (its size is what this one is compared with).
        const pending = inFlight.current;
        if (pending === null) return send(false);
        let waited = false;
        let cap = 0;
        const go = (unanswered: boolean): void => {
          if (waited) return;
          waited = true;
          window.clearTimeout(cap);
          send(unanswered);
        };
        cap = window.setTimeout(() => go(true), CLOSE_TAKE_WAIT_MS);
        const answered = (): void => go(false);
        void pending.then(answered, answered);
      };
      requestAnimationFrame(frame);
    },
    [cancelAuto, gridNow, nowWithOwner, ownerNow],
  );

  const fit = (): Promise<void> => runFit(null);

  const release = async (): Promise<void> => {
    setBusy(true);
    try {
      await releaseGrid(ctx);
    } finally {
      setBusy(false);
    }
  };

  return { fit, release, busy, canRelease: webOwns(owner), leaveThen, font };
}
