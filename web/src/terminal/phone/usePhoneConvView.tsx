// CVPHONE - the Conversation view on the phone: it opens by itself when the
// operator drags the terminal down (scrolls the history up) past K lines, over
// the upper part of `.kb-term-phone__watch`, and four paths bring the live
// terminal back (Back to live, the platform Back request, a send, Read mode).
//
// `useConvViewPanel` is desktop-only (`openConv` refuses on mobile, it measures
// `paneRef`/`hostRef` and is wired to the desktop panel), so the phone has its
// own thin wiring over the same trigger, pin, strip and box math. The view is a
// wrapper `div` OUTSIDE `.kb-term-phone__wrap` (it must not pan with the grid);
// the xterm is never resized, refitted or transformed.
//
// Server reads (the conversation, the live row) start only after the first
// scroll gesture, inside `PhoneConvData`, which is mounted lazily.

import { useCallback, useEffect, useRef, useState, type MutableRefObject, type ReactNode } from "react";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { useConversation } from "../../hooks/useConversation";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import type { ConvGates, ConvTerm } from "../convview/convTerm";
import { blockedFooter, CONV_COMPACT_MIN_PX, isStaleCapture } from "../convview/convState";
import { ConvRunContext, convRunState, useConvRunHost, type ConvRunState } from "../convview/ConvRun";
import { ConvView } from "../convview/ConvView";
import { useConvViewPrefs } from "../convview/convViewPrefs";
import { overlayBox } from "../convview/overlayBox";
import { findRuleRow, MIN_VIEW_ROWS, stripRowsFor } from "../convview/stripRows";
import type { ConvBuffer } from "../convview/convTerm";
import { useConvViewPin } from "../convview/useConvViewPin";
import { useConvViewTrigger, type ConvRefuseWhy } from "../convview/useConvViewTrigger";
import { CONV_MIN_VIEW_PX, type ConvCloseWhy } from "../convview/useConvViewPanel";
import { toast } from "../../lib/toast";
import { harnessCaps } from "../harnessCaps";
import { keyboardOpen, sampleKeyboardBaseline } from "./keyboardOpen";

/**
 * CVPHONE2: with the soft keyboard up the view may be as small as its COMPACT chrome (one 32 px toolbar row, no
 * Latest row, no footer) plus two list lines (`CONV_COMPACT_MIN_PX`, convState.ts, the one home of those
 * numbers). Keyboard down keeps the desktop's 120 px. UNVERIFIED on hardware.
 */
export const PHONE_CONV_KB_MIN_PX = CONV_COMPACT_MIN_PX;
export const PHONE_CONV_NO_ROOM_TEXT = "No room for the conversation view above the prompt. Close the keyboard or rotate to portrait.";
export const PHONE_CONV_KB_NO_ROOM_TEXT = "No room for the conversation view above the prompt while the keyboard is open.";
/** The blocked hint, naming the running agent. */
export function phoneBlockedText(harness: string): string {
  return `${blockedFooter(harness)}.`;
}
export const PHONE_CONV_BLOCKED_TEXT = phoneBlockedText("claude");
export const PHONE_CONV_NO_CAPTURE_TEXT = "No conversation has been captured for this session yet.";
export const PHONE_CONV_READ_FAILED_TEXT = "Could not read the conversation. Try again.";
/** A reason is said again after this long even when it did not change (ms). */
export const PHONE_CONV_HINT_COOLDOWN_MS = 30_000;
/** A gesture re-reads a failed or empty conversation at most this often (ms). */
export const PHONE_CONV_REFETCH_COOLDOWN_MS = 5_000;
/** An ineligible drag waits this long (ms) for the read to answer before its reason is no longer said. */
const PENDING_REFUSE_MS = 10_000;

type HintReason = "no-room" | "no-room-kb" | "blocked" | "no-capture" | "read-failed";
const HINT_TEXT: Record<HintReason, string> = {
  "no-room": PHONE_CONV_NO_ROOM_TEXT,
  "no-room-kb": PHONE_CONV_KB_NO_ROOM_TEXT,
  blocked: PHONE_CONV_BLOCKED_TEXT,
  "no-capture": PHONE_CONV_NO_CAPTURE_TEXT,
  "read-failed": PHONE_CONV_READ_FAILED_TEXT,
};

let clock: () => number = () => Date.now();
/** Test seam: the clock the hint and refetch cooldowns read. */
export function __setPhoneConvClock(fn: () => number): void {
  clock = fn;
}
// One toast per reason per terminal: said again only when the reason CHANGES or after the cooldown, never once per swipe.
const hinted = new Map<string, { reason: HintReason; at: number }>();
export function __resetPhoneConvHints(): void {
  hinted.clear();
  clock = () => Date.now();
}
function hint(termId: string, reason: HintReason, harness: string): void {
  const t = clock();
  const last = hinted.get(termId);
  if (last && last.reason === reason && t - last.at < PHONE_CONV_HINT_COOLDOWN_MS) return;
  hinted.set(termId, { reason, at: t });
  toast.info(reason === "blocked" ? phoneBlockedText(harness) : HINT_TEXT[reason]);
}

export type PhoneConvCloseWhy = ConvCloseWhy | "send" | "read";

/** The slice of the phone's Terminal this wiring reads beyond the trigger's. */
export interface PhoneConvTerm extends ConvTerm {
  onCursorMove?(cb: () => void): { dispose(): void };
  onResize?(cb: () => void): { dispose(): void };
}

export interface PhoneConvOpts {
  term: PhoneConvTerm | null;
  /** `.kb-term-phone__watch`: the containing block of the overlay. */
  watch: HTMLElement | null;
  mode: "watch" | "read";
  harness: string;
  /** FSR2: the terminal's renderer; a `"fullscreen"` Claude never auto-opens the view. */
  renderer?: "fullscreen";
  termId: string;
  sid: string | undefined;
  presumed: boolean;
}

interface Geo {
  /** px from the watch top to the view top. */
  top: number;
  height: number;
  stripRows: number;
  cellPx: number;
  maxStrip: number;
}

interface ConvData {
  eligible: boolean;
  blocked: boolean;
  stale: boolean;
  /** The eligibility read: pending (not answered), ok, none (no capture yet) or error. */
  status: "ok" | "none" | "error" | "pending";
  fetching: boolean;
  /** RUN: what the live row says about running a command (unknown without a row). */
  run: ConvRunState;
}

const NO_DATA: ConvData = { eligible: false, blocked: false, stale: false, status: "pending", fetching: false, run: "unknown" };

// CVPHONE2: the phone's strip is the prompt box floor (the divider is not rendered), and term.focus() is a
// no-op on the phone (the proxy owns the keyboard): the view's callbacks for those two have nothing to do.
const NOTHING = (): void => undefined;

/** Renders nothing: reads the conversation and the live row, reports what the gates need. */
function PhoneConvData(p: { sid: string; onData: (d: ConvData) => void; refetchRef: MutableRefObject<(() => void) | null> }): null {
  const q = useConversation(p.sid);
  const { rows } = useLiveSessions();
  const res = q.data;
  const eligible = res?.kind === "ok";
  const status: ConvData["status"] = res?.kind === "ok" ? "ok" : res?.kind === "none" ? "none" : q.isError ? "error" : "pending";
  const fetching = q.isFetching;
  const { refetch } = q;
  p.refetchRef.current = (): void => void refetch();
  const gen = res?.kind === "ok" ? res.conversation.capture_gen : undefined;
  const row = rows.find((r) => r.session_id === p.sid);
  const blocked = !!row?.blocked;
  const stale = isStaleCapture(row, gen);
  const run = convRunState(row, true);
  const { onData } = p;
  useEffect(() => {
    onData({ eligible, blocked, stale, status, fetching, run });
  }, [eligible, blocked, stale, status, fetching, run, onData]);
  return null;
}

/**
 * The view's box inside the watch, or null (raw scrolling). Pure over measured
 * rects: `screen` is the `.xterm-screen` rect, `watch` the watch rect.
 */
export function phoneConvBox(i: {
  watch: { top: number; height: number };
  screen: { top: number; height: number };
  rows: number;
  stripRows: number;
  floorRows: number;
  /** Smallest view that is worth showing (default `CONV_MIN_VIEW_PX`; CVTYPE lowers it with the keyboard up). */
  minViewPx?: number;
  /** CVPHONE2: start at the watch top (0) and end at the strip, even when the screen starts lower. */
  fromWatchTop?: boolean;
}): { top: number; height: number } | null {
  const minViewPx = i.minViewPx ?? CONV_MIN_VIEW_PX;
  const box = overlayBox({
    paneRect: i.watch,
    screenRect: i.screen,
    rows: i.rows,
    stripRows: i.stripRows,
    minViewPx,
    floorRows: i.floorRows,
  });
  if (!box) return null;
  // The grid can be taller than the watch (its top rows are clipped: the screen
  // top is negative) or shorter (it sits at the watch bottom): the view spans
  // the intersection, from the screen top (never above the watch top) down to the strip.
  if (i.fromWatchTop) {
    const h = Math.min(box.height, i.watch.height);
    return h >= minViewPx ? { top: 0, height: h } : null;
  }
  const top = Math.max(0, i.screen.top - i.watch.top);
  const height = Math.min(box.height, i.watch.height) - top;
  if (!(height >= minViewPx)) return null;
  return { top, height };
}

/**
 * The screen row of the prompt box's top rule. `findRuleRow` scans up from the cursor row; while Claude works
 * the cursor can be parked elsewhere (a spinner line above the box) and that scan finds nothing, so a second
 * look takes the box from the bottom: the last rule on the screen is the box's bottom rule, the nearest one
 * above it is the top. CVPHONE2.
 */
function promptRuleRow(buf: ConvBuffer, rows: number): number | null {
  const direct = findRuleRow(buf, rows);
  if (direct !== null) return direct;
  const from = (cursorY: number): ConvBuffer => ({
    type: buf.type,
    viewportY: buf.viewportY,
    baseY: buf.baseY,
    length: buf.length,
    getLine: (y) => buf.getLine(y),
    cursorY,
  });
  const bottom = findRuleRow(from(rows - 1), rows);
  if (bottom === null || bottom < 1) return null;
  return findRuleRow(from(bottom - 1), rows);
}

export function usePhoneConvView(o: PhoneConvOpts): {
  /** Rendered as the last child of the watch div. */
  view: ReactNode;
  /** A manual drag was seen: start the lazy reads and arm the trigger. */
  arm: () => void;
  close: (why: PhoneConvCloseWhy) => void;
  open: boolean;
  /** Run a scroll of the xterm that must not read as the operator's (cursor follow's snap). */
  noteProgrammatic: (fn: () => void) => void;
  /** False while the operator is reading history: the cursor follow must not snap to the bottom. */
  shouldSnap: () => boolean;
  /** The operator typed or sent: reading history is over, the follow may snap again. */
  noteKey: () => void;
} {
  const { term, watch, mode, harness, termId, sid, presumed } = o;
  const renderer = o.renderer;
  const saved = useConvViewPrefs();
  const rawOn = saved.raw.has(termId);
  const termRef = useRef<PhoneConvTerm | null>(null);
  // A partial fake (a test, a half-built Terminal) never reaches the trigger.
  termRef.current =
    term && typeof term.onScroll === "function" && typeof term.scrollToBottom === "function" && term.buffer?.active ? term : null;
  const watchRef = useRef(watch);
  watchRef.current = watch;

  const [probe, setProbe] = useState(false);
  const probeRef = useRef(false);
  const startProbe = useCallback((): void => {
    if (probeRef.current) return;
    probeRef.current = true;
    setProbe(true);
  }, []);
  const [data, setData] = useState<ConvData>(NO_DATA);
  const dataRef = useRef<ConvData>(NO_DATA);
  dataRef.current = data;
  const refetchRef = useRef<(() => void) | null>(null);
  const onData = useCallback(
    (d: ConvData): void =>
      setData((p) =>
        p.eligible === d.eligible && p.blocked === d.blocked && p.stale === d.stale && p.status === d.status && p.fetching === d.fetching && p.run === d.run
          ? p
          : d,
      ),
    [],
  );
  // RUN: null unless the harness runs a `!` line as a shell command; a presumed binding is never ready.
  const runValue = useConvRunHost({ termId, harness, state: sid && !presumed ? data.run : "unknown" });
  const gatesRef = useRef<ConvGates>({ raw: false, ineligible: true, blocked: false, stale: false, harnessOk: false });
  gatesRef.current = { raw: rawOn, ineligible: !data.eligible, blocked: data.blocked, stale: data.stale, harnessOk: harnessCaps(harness, renderer).convAutoOpen };
  // The operator is reading history (a manual drag, until a key or send, or the view closing): the cursor
  // follow must not snap the xterm to the bottom under them.
  const readingRef = useRef(false);
  // A drag past K was refused while the eligibility read had not answered: the reason is said when it does.
  const refusedPendingAt = useRef<number | null>(null);
  const lastRefetchAt = useRef(-Infinity);

  const openRef = useRef(false);
  const [open, setOpen] = useState(false);
  const [geo, setGeo] = useState<Geo | null>(null);

  /** The pieces `measure` needs exist (a null `measure` is then a geometry verdict, not "not ready"). */
  const canMeasure = (): boolean => {
    const t = termRef.current;
    return !!t && !!watchRef.current && !!t.element?.querySelector(".xterm-screen") && t.buffer.active.type === "normal";
  };

  /** The geometry the view would have right now, or null (raw scrolling then). */
  const measure = (kb = keyboardOpen()): Geo | null => {
    const t = termRef.current;
    const w = watchRef.current;
    const screen = t?.element?.querySelector<HTMLElement>(".xterm-screen");
    if (!t || !w || !screen) return null;
    const buf = t.buffer.active;
    if (buf.type !== "normal") return null;
    const rows = t.rows;
    const ruleRow = promptRuleRow(buf, rows);
    // CVPHONE2: the strip is exactly the prompt box floor (no +3 margin, the remembered desktop drag
    // ignored), with the keyboard up AND down: the view runs from the watch top down to the box. Without a
    // rule the cursor formula decides.
    let strip: number | null;
    // A floor leaving fewer than MIN_VIEW_ROWS rows for the view closes it (raw scrolling).
    if (ruleRow !== null) strip = ruleRow >= MIN_VIEW_ROWS ? rows - ruleRow : null;
    else strip = stripRowsFor({ rows, cursorY: buf.cursorY, ruleRow: null, dragged: null, floorOn: false });
    if (strip === null) return null;
    const sr = screen.getBoundingClientRect();
    const wr = w.getBoundingClientRect();
    const box = phoneConvBox({
      watch: wr,
      screen: sr,
      rows,
      stripRows: strip,
      floorRows: ruleRow !== null ? rows - ruleRow : 0,
      minViewPx: kb ? PHONE_CONV_KB_MIN_PX : CONV_MIN_VIEW_PX,
      fromWatchTop: true,
    });
    if (!box) return null;
    const half = Math.floor(rows / 2);
    return {
      top: box.top,
      height: box.height,
      stripRows: strip,
      cellPx: sr.height / rows,
      maxStrip: Math.min(rows - MIN_VIEW_ROWS, Math.max(half, strip)),
    };
  };

  const close = (why: PhoneConvCloseWhy): void => {
    if (!openRef.current) return;
    openRef.current = false;
    setOpen(false);
    setGeo(null);
    trigger.noteClosed();
    // The Raw peek (reading history on purpose) keeps the follow from snapping; any other close leaves the xterm at the bottom.
    if (why !== "peek") readingRef.current = false;
    // The Raw peek holds auto-open off until the operator scrolls to the bottom themselves; every
    // other close is satisfied at once (the pin left the xterm at the bottom).
    if (why !== "peek") {
      const b = termRef.current?.buffer.active;
      if (b && b.viewportY >= b.baseY) trigger.noteAtBottom();
    }
  };
  const closeRef = useRef(close);
  closeRef.current = close;
  // The view's callbacks keep their identity (they reach the current `close` through the ref): `ConvView`
  // is memoised, and a new function each render would render it with every render of the phone view.
  const onViewClose = useCallback((): void => closeRef.current("back"), []);
  const onRawScrollback = useCallback((): void => closeRef.current("peek"), []);

  /** Open the view; false = declined (no geometry, no session, already open). */
  const openConv = (): boolean => {
    const t = termRef.current;
    if (!t || !sid || openRef.current) return false;
    const kb = keyboardOpen();
    const g = measure(kb);
    if (!g) {
      // A geometry decline (the screen is measurable, the buffer is the normal one) is said (once per reason,
      // re-said after the cooldown), never a silent raw scroll; no screen / alternate buffer is not a geometry problem.
      if (canMeasure()) hint(termId, kb ? "no-room-kb" : "no-room", harness);
      return false;
    }
    openRef.current = true;
    setGeo(g);
    setOpen(true);
    // A scroll issued inside xterm's own onScroll handler is overwritten by the outer one: defer.
    queueMicrotask(() => trigger.noteProgrammatic(() => termRef.current?.scrollToBottom()));
    return true;
  };

  const trigger = useConvViewTrigger({
    termRef,
    scopeEl: watch ? (watch.closest<HTMLElement>("[data-kb-term-root]") ?? watch) : null,
    enabled: mode === "watch" && term !== null && termRef.current !== null,
    onOpen: () => openConv(),
    gates: () => {
      // A gesture that would otherwise open it starts the eligibility read (harnesses with convAutoOpen).
      if (harnessCaps(harness, renderer).convAutoOpen && !rawOn && sid) startProbe();
      // CVPHONE2: a stale capture does not refuse a deliberate drag on the phone: the view opens and its
      // footer says "stale" (the real value still reaches the view through the live row).
      return { ...gatesRef.current, stale: false };
    },
    // CVPHONE2: a slow read must not eat the window: a hard cap from the intent, not 3 s.
    deferFrom: "answer",
    onRefuse: (why: ConvRefuseWhy): void => {
      if (!sid || !harnessCaps(harness, renderer).convAutoOpen) return;
      if (why === "blocked") hint(termId, "blocked", harness);
      else if (why === "ineligible") {
        const st = dataRef.current.status;
        if (st === "none") hint(termId, "no-capture", harness);
        else if (st === "error") hint(termId, "read-failed", harness);
        else refusedPendingAt.current = clock();
      }
    },
    bindKey: term,
  });
  useConvViewPin(termRef, open, trigger.noteProgrammatic, term);

  const arm = useCallback((): void => {
    // Only a terminal whose harness has convAutoOpen (claude, omp) and a session has a Conversation view to read; other harnesses or session-less phones keep PHIN1's follow.
    if (harnessCaps(harness, renderer).convAutoOpen && sid) readingRef.current = true;
    if (harnessCaps(harness, renderer).convAutoOpen && sid && !rawOn) {
      startProbe();
      // A failed or empty read is not final: a new gesture asks again (once per cooldown, never while a
      // request is in flight). The gesture itself still falls to raw scrolling; the answer resumes it.
      const d = dataRef.current;
      const t = clock();
      if (probeRef.current && (d.status === "error" || d.status === "none") && !d.fetching && t - lastRefetchAt.current >= PHONE_CONV_REFETCH_COOLDOWN_MS) {
        lastRefetchAt.current = t;
        refetchRef.current?.();
      }
    }
    trigger.arm();
  }, [harness, renderer, sid, rawOn, startProbe, trigger]);
  const shouldSnap = useCallback((): boolean => !readingRef.current, []);
  const noteKey = useCallback((): void => {
    readingRef.current = false;
  }, []);

  // CVPHONE2: warm the eligibility read as soon as a terminal whose harness has convAutoOpen (claude, omp) and a session is on screen in Watch,
  // not at the first drag: one fetch per session (staleTime Infinity, SSE invalidates).
  useEffect(() => {
    if (harnessCaps(harness, renderer).convAutoOpen && sid && !rawOn && mode === "watch") startProbe();
  }, [harness, renderer, sid, rawOn, mode, startProbe]);
  // A drag that was refused while the read was still pending says why once the read answers none or failed.
  useEffect(() => {
    const at = refusedPendingAt.current;
    if (at === null || data.status === "pending") return;
    refusedPendingAt.current = null;
    if (clock() - at > PENDING_REFUSE_MS) return;
    if (data.status === "none") hint(termId, "no-capture", harness);
    else if (data.status === "error") hint(termId, "read-failed", harness);
  }, [data.status, termId]);

  // CVTYPE: the lazy eligibility read answered after a short first drag deferred the open: resume it
  // (the desktop panel does the same). The trigger keeps every cancel rule (3 s, a new touch, the bottom).
  useEffect(() => {
    if (data.eligible) trigger.resume();
  }, [data.eligible, trigger]);
  // CVTYPE: the keyboard baseline is sampled while the keyboard is still down (mount, any window resize; every `keyboardOpen()` read samples too, so no extra visual-viewport listener).
  useEffect(() => {
    sampleKeyboardBaseline();
    const sample = (): void => sampleKeyboardBaseline();
    window.addEventListener("resize", sample);
    return () => window.removeEventListener("resize", sample);
  }, []);

  // Close paths that are state, not events.
  useEffect(() => {
    if (rawOn) closeRef.current("raw");
  }, [rawOn]);
  useEffect(() => {
    if (mode === "read") closeRef.current("read");
  }, [mode]);
  const prevBlocked = useRef(false);
  useEffect(() => {
    if (data.blocked && !prevBlocked.current && openRef.current) hint(termId, "blocked", harness);
    if (data.blocked && !prevBlocked.current) closeRef.current("blocked");
    prevBlocked.current = data.blocked;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data.blocked]);
  // Android Back: registered when the view opens, i.e. AFTER the Sheet's watcher, so it closes first.
  useCloseRequest(open, () => closeRef.current("back"));

  // While open the box follows the watch and the screen resizing (the soft keyboard shrinks the
  // watch through --kb-term-vvh), the visual viewport, the prompt box growing and a grid change.
  useEffect(() => {
    const t = termRef.current;
    if (!open || !t) return;
    const screen = t.element?.querySelector<HTMLElement>(".xterm-screen") ?? null;
    let raf = 0;
    const run = (): void => {
      raf = 0;
      if (!openRef.current) return;
      const kb = keyboardOpen();
      const g = measure(kb);
      if (!g) {
        closeRef.current("geometry");
        hint(termId, kb ? "no-room-kb" : "no-room", harness);
        return;
      }
      setGeo((p) =>
        p && p.top === g.top && p.height === g.height && p.stripRows === g.stripRows && p.cellPx === g.cellPx && p.maxStrip === g.maxStrip ? p : g,
      );
    };
    const schedule = (): void => {
      if (raf) return;
      raf = -1;
      const id = window.requestAnimationFrame(run);
      // A synchronous callback already reset `raf`: keep it that way.
      if (raf === -1) raf = id;
    };
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(schedule);
    if (ro) {
      if (watch) ro.observe(watch);
      if (screen) ro.observe(screen);
    }
    const vv = window.visualViewport;
    vv?.addEventListener("resize", schedule);
    // CVTYPE: the phone scroller / cursor follow pan the wrap while typing: re-place, never close.
    const wrapEl = watch?.querySelector<HTMLElement>(".kb-term-phone__wrap") ?? null;
    wrapEl?.addEventListener("scroll", schedule, { passive: true });
    // CVPHONE2: the phone panel's fullscreen command resizes the sheet without a window resize.
    document.addEventListener("fullscreenchange", schedule);
    const cursor = t.onCursorMove?.(schedule);
    const resize = t.onResize?.(schedule);
    schedule();
    return () => {
      ro?.disconnect();
      vv?.removeEventListener("resize", schedule);
      wrapEl?.removeEventListener("scroll", schedule);
      document.removeEventListener("fullscreenchange", schedule);
      cursor?.dispose();
      resize?.dispose();
      if (raf > 0) window.cancelAnimationFrame(raf);
    };
    // `measure` reads refs only; `term` re-binds after a re-created Terminal.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, watch, term]);
  const view: ReactNode =
    probe && sid ? (
      <>
        <PhoneConvData sid={sid} onData={onData} refetchRef={refetchRef} />
        {open && geo ? (
          <div className="kb-term-phone__conv" data-testid="kb-term-phone-conv" style={{ top: geo.top, height: geo.height }}>
            <ConvRunContext.Provider value={runValue}>
              <ConvView
                sid={sid}
                presumed={presumed}
                harness={harness}
                termId={termId}
                rows={term?.rows ?? 0}
                stripRows={geo.stripRows}
                onStripRows={NOTHING}
                phone
                onClose={onViewClose}
                height={geo.height}
                cellPx={geo.cellPx}
                maxStripRows={geo.maxStrip}
                onRawScrollback={onRawScrollback}
                onFocusTerm={NOTHING}
              />
            </ConvRunContext.Provider>
          </div>
        ) : null}
      </>
    ) : null;

  return { view, arm, close, open, noteProgrammatic: trigger.noteProgrammatic, shouldSnap, noteKey };
}
