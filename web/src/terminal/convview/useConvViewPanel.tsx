// CVVIEW - the Conversation view's wiring into the desktop terminal panel.
//
// Scrolling the terminal up opens a read view of the session over the upper part
// of the pane; the live strip (the agent's prompt box and footer) stays visible
// and typeable underneath. The xterm is never resized, refitted or transformed:
// the view is an absolutely positioned sibling of `.kb-term__view`.
//
// This module imports no `@xterm/*` (the structural `PanelTerm` below is all it
// reads); the panel owns the Terminal and the events that need it (keys, data,
// wheel) and reads the open flag through `openRef`.

import { useCallback, useEffect, useMemo, useRef, useState, type Dispatch, type RefObject, type SetStateAction } from "react";
import { useConversation } from "../../hooks/useConversation";
import { toast } from "../../lib/toast";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { harnessCaps } from "../harnessCaps";
import { useTermRail } from "../rail/context";
import type { ConvGates, ConvTerm } from "./convTerm";
import { convRunState, useConvRunHost } from "./ConvRun";
import { isStaleCapture } from "./convState";
import { prefs as convPrefs, useConvViewPrefs } from "./convViewPrefs";
import { overlayBox } from "./overlayBox";
import { findRuleRow, MIN_VIEW_ROWS, stripRowsFor } from "./stripRows";
import { useConvViewPin } from "./useConvViewPin";
import { useConvViewTrigger } from "./useConvViewTrigger";

/** The Conversation view keeps at least this much height above the strip (px). */
export const CONV_MIN_VIEW_PX = 120;
/** The "not available yet" caption stays this long in the status line. */
export const CONV_HINT_MS = 8_000;
export const CONV_HINT_TEXT = "Conversation view: not available yet (no capture for this terminal)";
/** A manual open that the geometry declines (the prompt box leaves under CONV_MIN_VIEW_PX). */
export const CONV_NO_ROOM_TEXT = "Not enough room above the prompt for the conversation view";

export type ConvCloseWhy = "back" | "esc" | "enter" | "find" | "raw" | "blocked" | "geometry" | "peek" | "undo" | "mobile";

/** What the panel's Terminal offers beyond the trigger's structural slice. */
export interface PanelTerm extends ConvTerm {
  focus(): void;
  onCursorMove(cb: () => void): { dispose(): void };
  onResize(cb: () => void): { dispose(): void };
}

export interface ConvGeometry {
  height: number;
  stripRows: number;
  cellPx: number;
  maxStrip: number;
}

export interface ConvPanelOpts {
  termRef: RefObject<PanelTerm | null>;
  hostRef: RefObject<HTMLElement | null>;
  paneRef: RefObject<HTMLElement | null>;
  panelEl: HTMLElement | null;
  /** The Terminal instance (state): a change re-binds the trigger and the pin. */
  termInst: unknown;
  isMobile: boolean;
  harness: string;
  /** FSR2: the terminal's renderer; a `"fullscreen"` Claude never auto-opens the view. */
  renderer?: "fullscreen";
  termId: string;
  gridRows: number;
  liveRows: readonly LiveStatusRow[];
  setStatus: Dispatch<SetStateAction<string | null>>;
  /** Shared with the panel's terminal handlers, which are created once per Terminal. */
  openRef: { current: boolean };
  closeRef: { current: (why: ConvCloseWhy) => void };
}

export function useConvViewPanel(o: ConvPanelOpts) {
  const rail = useTermRail();
  const convSid = rail.sid || undefined;
  const convSavedPrefs = useConvViewPrefs();
  const rawOn = convSavedPrefs.raw.has(o.termId);
  const convStripRef = useRef<number | null>(null);
  convStripRef.current = convSavedPrefs.strip;
  const { termRef, hostRef, paneRef, panelEl, termInst, isMobile, setStatus, liveRows } = o;
  const convOpenRef = o.openRef;
  const [convOpen, setConvOpen] = useState(false);
  const [convGeo, setConvGeo] = useState<ConvGeometry | null>(null);
  // Eligibility is lazy: no conversation read happens before the first scroll intent.
  const [convProbe, setConvProbe] = useState(false);
  const convProbeRef = useRef(false);
  const probeConv = useCallback((): void => {
    if (convProbeRef.current) return;
    convProbeRef.current = true;
    setConvProbe(true);
  }, []);
  const convQuery = useConversation(convProbe ? convSid : undefined);
  const convResult = convQuery.data;
  const convEligible = convResult?.kind === "ok";
  const convGen = convResult?.kind === "ok" ? convResult.conversation.capture_gen : undefined;
  const convLive = convSid ? liveRows.find((r) => r.session_id === convSid) : undefined;
  const convBlocked = !!convLive?.blocked;
  const convStale = isStaleCapture(convLive, convGen);
  // RUN: null unless the harness runs a `!` line as a shell command; a presumed binding is never ready.
  const convRun = useConvRunHost({ termId: o.termId, harness: o.harness, state: convRunState(convLive, !!convSid && !rail.presumed) });
  const convGatesRef = useRef<ConvGates>({ raw: false, ineligible: true, blocked: false, stale: false, harnessOk: false });
  convGatesRef.current = {
    raw: rawOn,
    ineligible: !convEligible,
    blocked: convBlocked,
    stale: convStale,
    harnessOk: harnessCaps(o.harness, o.renderer).convAutoOpen,
  };
  const convTermRef = termRef;

  /** The geometry the view would have right now, or null (raw scrolling then). */
  const measureConv = (): ConvGeometry | null => {
    const term = termRef.current;
    const pane = paneRef.current;
    const screen = hostRef.current?.querySelector<HTMLElement>(".xterm-screen");
    if (!term || !pane || !screen) return null;
    const buf = term.buffer.active;
    if (buf.type !== "normal") return null;
    const rows = term.rows;
    // The prompt box's top rule decides the strip floor; no rule found = the cursor formula.
    const ruleRow = findRuleRow(buf, rows);
    const strip = stripRowsFor({
      rows,
      cursorY: buf.cursorY,
      ruleRow,
      dragged: convStripRef.current,
      floorOn: ruleRow !== null,
    });
    if (strip === null) return null;
    const screenRect = screen.getBoundingClientRect();
    const box = overlayBox({
      paneRect: pane.getBoundingClientRect(),
      screenRect,
      rows,
      stripRows: strip,
      minViewPx: CONV_MIN_VIEW_PX,
      floorRows: ruleRow !== null ? rows - ruleRow : 0,
    });
    if (!box) return null;
    const half = Math.floor(rows / 2);
    return {
      height: box.height,
      stripRows: strip,
      cellPx: screenRect.height / rows,
      maxStrip: Math.min(rows - MIN_VIEW_ROWS, Math.max(half, strip)),
    };
  };

  const closeConv = (why: ConvCloseWhy): void => {
    if (!convOpenRef.current) return;
    convOpenRef.current = false;
    setConvOpen(false);
    setConvGeo(null);
    convTrigger.noteClosed();
    // The Raw scrollback peek keeps auto-open off until the operator scrolls back to the
    // bottom themselves; every other close is satisfied at once, because the pin left the
    // xterm at the bottom (the trigger only sees a bottom onScroll when the xterm moves).
    if (why !== "peek") {
      const b = termRef.current?.buffer.active;
      if (b && b.viewportY >= b.baseY) convTrigger.noteAtBottom();
    }
    termRef.current?.focus();
  };
  o.closeRef.current = closeConv;

  /** Open the view; false = declined (no geometry, no session, already open). */
  const openConv = (): boolean => {
    const term = termRef.current;
    if (!term || isMobile || !convSid || convOpenRef.current) return false;
    const geo = measureConv();
    if (!geo) return false;
    convOpenRef.current = true;
    setConvGeo(geo);
    setConvOpen(true);
    // A scroll issued inside xterm's own onScroll handler is overwritten by the outer
    // scroll, so the first pin is deferred as well.
    queueMicrotask(() => convTrigger.noteProgrammatic(() => termRef.current?.scrollToBottom()));
    return true;
  };

  const convTrigger = useConvViewTrigger({
    termRef: convTermRef,
    scopeEl: panelEl ? ((panelEl.closest(".kb-termshell") as HTMLElement | null) ?? panelEl) : null,
    enabled: !isMobile && termInst !== null,
    onOpen: () => openConv(),
    onUndo: () => o.closeRef.current("undo"),
    gates: () => {
      // A gesture that would otherwise open it starts the eligibility read (harnesses with convAutoOpen).
      if (harnessCaps(o.harness, o.renderer).convAutoOpen && !rawOn) probeConv();
      return convGatesRef.current;
    },
    bindKey: termInst,
  });
  useConvViewPin(convTermRef, convOpen, convTrigger.noteProgrammatic, termInst);

  // The (lazy) eligibility answer landed: a scroll that was refused only for want of it
  // opens now, so ONE continuous gesture on a cold terminal is enough.
  useEffect(() => {
    if (convEligible) convTrigger.resume();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [convEligible]);

  // The first deliberate upward wheel over the panel starts the (lazy) eligibility read.
  useEffect(() => {
    if (!panelEl || isMobile || rawOn || !harnessCaps(o.harness, o.renderer).convAutoOpen) return;
    const onWheel = (e: WheelEvent): void => {
      if (e.deltaY >= 0 || e.ctrlKey) return;
      const t = e.target instanceof Node ? e.target : null;
      const scope = (panelEl.closest(".kb-termshell") as HTMLElement | null) ?? panelEl;
      if (t && scope.contains(t)) probeConv();
    };
    document.addEventListener("wheel", onWheel, { capture: true, passive: true });
    return () => document.removeEventListener("wheel", onWheel, true);
  }, [panelEl, isMobile, rawOn, o.harness, o.renderer, probeConv]);

  // The one-per-browser caption when there is nothing to show yet.
  const convUnavailable = convProbe && (!convSid || (convQuery.isFetched && !convEligible));
  const convHintTimer = useRef<number | null>(null);
  useEffect(() => {
    if (!convUnavailable || convSavedPrefs.hintSeen) return;
    convPrefs.setHintSeen(true);
    setStatus(CONV_HINT_TEXT);
    convHintTimer.current = window.setTimeout(() => {
      convHintTimer.current = null;
      setStatus((cur) => (cur === CONV_HINT_TEXT ? null : cur));
    }, CONV_HINT_MS);
  }, [convUnavailable, convSavedPrefs.hintSeen]);

  // A manual open waits for the eligibility read.
  const [convWantManual, setConvWantManual] = useState(false);
  useEffect(() => {
    if (!convWantManual) return;
    if (convEligible) {
      setConvWantManual(false);
      if (openConv()) termRef.current?.focus();
      else if (termRef.current && !convOpenRef.current) toast.info(CONV_NO_ROOM_TEXT);
    } else if (convUnavailable) {
      setConvWantManual(false);
      setStatus(CONV_HINT_TEXT);
      toast.info(CONV_HINT_TEXT);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [convWantManual, convEligible, convUnavailable]);
  const openConvManual = (): void => {
    if (convOpenRef.current) return;
    probeConv();
    if (!convSid) {
      setStatus(CONV_HINT_TEXT);
      toast.info(CONV_HINT_TEXT);
      return;
    }
    setConvWantManual(true);
  };

  // Close paths that are state, not events.
  useEffect(() => {
    if (rawOn) o.closeRef.current("raw");
  }, [rawOn]);
  useEffect(() => {
    if (isMobile) o.closeRef.current("mobile");
  }, [isMobile]);
  const prevBlockedRef = useRef(false);
  useEffect(() => {
    if (convBlocked && !prevBlockedRef.current) o.closeRef.current("blocked");
    prevBlockedRef.current = convBlocked;
  }, [convBlocked]);
  useEffect(
    () => () => {
      if (convHintTimer.current !== null) window.clearTimeout(convHintTimer.current);
    },
    [],
  );

  // While open the box follows every refit, font change, fullscreen toggle and the
  // prompt box growing upward (cursor moves); a null measurement closes (raw scrolling).
  const recomputeConv = (): void => {
    if (!convOpenRef.current) return;
    const geo = measureConv();
    if (!geo) {
      closeConv("geometry");
      return;
    }
    setConvGeo((prev) =>
      prev && prev.height === geo.height && prev.stripRows === geo.stripRows && prev.cellPx === geo.cellPx && prev.maxStrip === geo.maxStrip
        ? prev
        : geo,
    );
  };
  const recomputeRef = useRef(recomputeConv);
  recomputeRef.current = recomputeConv;
  useEffect(() => {
    // `termInst` is the re-bind key; the Terminal itself is read from the ref.
    const term = termRef.current;
    if (!convOpen || !term || isMobile) return;
    const pane = paneRef.current;
    const screen = hostRef.current?.querySelector<HTMLElement>(".xterm-screen");
    let raf = 0;
    const schedule = (): void => {
      if (raf) return;
      raf = window.requestAnimationFrame(() => {
        raf = 0;
        recomputeRef.current();
      });
    };
    const ro = new ResizeObserver(schedule);
    if (screen) ro.observe(screen);
    if (pane) ro.observe(pane);
    const cursor = term.onCursorMove(schedule);
    const resize = term.onResize(schedule);
    schedule();
    return () => {
      ro.disconnect();
      cursor.dispose();
      resize.dispose();
      if (raf) window.cancelAnimationFrame(raf);
    };
  }, [convOpen, termInst, isMobile]);
  useEffect(() => {
    recomputeRef.current();
  }, [convSavedPrefs.strip]);

  // The view's props keep their identity while their inputs do: the panel re-renders on
  // every terminal state change, and a new object or callback each time would defeat any
  // memo on `<ConvView>`. The close callbacks go through `closeRef` (assigned on every
  // render above), so they always reach the current `closeConv`.
  const closeRef = o.closeRef;
  const onStripRows = useCallback((n: number): void => convPrefs.setStrip(n), []);
  const onViewClose = useCallback((): void => closeRef.current("back"), [closeRef]);
  const onRawScrollback = useCallback((): void => closeRef.current("peek"), [closeRef]);
  const onFocusTerm = useCallback((): void => termRef.current?.focus(), [termRef]);
  const presumed = !!rail.presumed;
  const { harness, termId, gridRows } = o;
  const view = useMemo(
    () =>
      convOpen && convGeo && convSid
        ? {
            sid: convSid,
            presumed,
            harness,
            termId,
            rows: gridRows,
            stripRows: convGeo.stripRows,
            onStripRows,
            onClose: onViewClose,
            height: convGeo.height,
            cellPx: convGeo.cellPx,
            maxStripRows: convGeo.maxStrip,
            onRawScrollback,
            onFocusTerm,
          }
        : null,
    [convOpen, convGeo, convSid, presumed, harness, termId, gridRows, onStripRows, onViewClose, onRawScrollback, onFocusTerm],
  );

  return {
    close: closeConv,
    openManual: openConvManual,
    /** RUN: the value of `ConvRunContext` around `<ConvView>` (null = Run is not offered). */
    run: convRun,
    /** The props of `<ConvView>` while it is open, else null. */
    view,
    /** The two More-menu entries: the manual open and the Raw terminal switch. */
    menu: (
      <>
        <button
          type="button"
          className="kb-term__btn kb-term__btn--menu"
          data-testid="kb-term-conversation"
          onClick={(e) => {
            e.currentTarget.closest("details")?.removeAttribute("open");
            openConvManual();
          }}
        >
          Conversation
        </button>
        <label className="kb-convview-menuitem" data-testid="kb-term-raw-label" title="This terminal, this browser">
          <input
            type="checkbox"
            data-testid="kb-term-raw"
            checked={rawOn}
            onChange={(e) => {
              convPrefs.setRaw(o.termId, e.target.checked);
              if (e.target.checked) closeConv("raw");
            }}
          />
          Raw terminal
          <span className="kb-convview-menuitem__hint">This terminal, this browser</span>
        </label>
      </>
    ),
  };
}
