// The Conversation view on the phone: the session's history as a readable list over the upper part of
// `.kb-term-phone__watch`. It opens on one thing, the title bar's Conversation icon, and closes on four: its
// own Close button, that icon again, the platform Back request and Read mode. A drag scrolls the terminal's
// own history; nothing the operator types, sends or answers, and no change of room, closes it.
//
// The prompt always has its room: the view ends at the first row of what the agent is asking or offering at
// the bottom of the screen. With too little left above that row the view collapses to its bar, and goes out
// of sight when not even the bar fits; it stays open and mounted, and is back at its place when there is room.
//
// Empty rows under the prompt (a young session, a tall question just answered) are not the prompt's: while the
// whole view shows, the terminal is moved down by them, past the edge of the watch, and the room is the view's.
//
// The view is a wrapper `div` OUTSIDE `.kb-term-phone__wrap` (it must not pan with the grid); the xterm is
// never resized or refitted.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type MutableRefObject, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { ConversationResult } from "../../api/sessions";
import { tailShows } from "../../hooks/useConvTail";
import { useConversation } from "../../hooks/useConversation";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import type { ConvTerm } from "../convview/convTerm";
import { CONV_COMPACT_MIN_PX } from "../convview/convState";
import { ConvRunContext, convRunState, useConvRunHost, type ConvRunState } from "../convview/ConvRun";
import { ConvView } from "../convview/ConvView";
import { readerWasOpen, rememberReader } from "../convview/readerMemory";
import { blankRowsBelow, promptTopRow, stripRowsFor } from "../convview/stripRows";
import { useConvViewPin } from "../convview/useConvViewPin";
import { toast } from "../../lib/toast";
import { agentOnAltScreen, harnessCaps } from "../harnessCaps";
import { keyboardOpen, sampleKeyboardBaseline } from "./keyboardOpen";

export const PHONE_CONV_NO_CAPTURE_TEXT = "No conversation has been captured for this session yet.";
export const PHONE_CONV_READ_FAILED_TEXT = "Could not read the conversation. Try again.";
/** Why the view is collapsed to its bar. */
export const PHONE_CONV_NO_ROOM_TEXT = "Not enough room above the prompt.";
export const PHONE_CONV_KEYBOARD_TEXT = "Not enough room with the keyboard open.";
export const PHONE_CONV_QUESTION_TEXT = "Not enough room above the question.";
export const PHONE_CONV_ALT_TEXT = "A full-screen program is running.";
/** The smallest whole view with the keyboard down (px). */
export const PHONE_CONV_MIN_PX = 120;
/** The smallest whole view with the keyboard up: the compact view's bar and two list lines. */
export const PHONE_CONV_KB_MIN_PX = CONV_COMPACT_MIN_PX;
/** The collapsed view: its one bar, a touch target high. */
export const PHONE_CONV_BAR_PX = 44;

/**
 * Rows that fill are followed in the same frame; rows that empty only once they stayed empty this long (ms):
 * a program that repaints its screen in two writes clears them for a moment.
 */
const BLANK_SETTLE_MS = 150;

/** The slice of the phone's Terminal this wiring reads. */
export interface PhoneConvTerm extends ConvTerm {
  readonly options?: { readonly fontSize?: number };
  onWriteParsed?(cb: () => void): { dispose(): void };
  onResize?(cb: () => void): { dispose(): void };
}

export interface PhoneConvOpts {
  term: PhoneConvTerm | null;
  /** `.kb-term-phone__watch`: the containing block of the overlay. */
  watch: HTMLElement | null;
  mode: "watch" | "read";
  harness: string;
  /** The terminal's renderer; a `"fullscreen"` Claude has no Conversation view, a `"fullscreen"` omp has. */
  renderer?: "fullscreen";
  termId: string;
  sid: string | undefined;
  presumed: boolean;
}

/** What the watch has room for: the whole view, its bar alone, or nothing. */
export type PhoneConvShape = "view" | "bar" | "none";

interface Geo {
  shape: PhoneConvShape;
  /** The whole view's height; collapsed, the last one it had. */
  height: number;
  /** Why it is collapsed, or null. */
  collapsed: string | null;
  /** The terminal's text size, the view's own default. */
  termFontPx: number | null;
}

/** The answer of the conversation read; pending = none yet. */
type ReadStatus = "pending" | "ok" | "none" | "error";

interface ConvData {
  status: ReadStatus;
  /** The agent is waiting for an answer: the strip holds a question instead of the prompt box. */
  blocked: boolean;
  /** What the live row says about running a command (unknown without a row). */
  run: ConvRunState;
}

const NO_DATA: ConvData = { status: "pending", blocked: false, run: "unknown" };

/** The input proxy, not the xterm, owns the keyboard on the phone: there is no focus to hand back. */
const NOTHING = (): void => undefined;

function statusOf(res: ConversationResult | undefined, failed: boolean): ReadStatus {
  if (res) return res.kind === "ok" ? "ok" : "none";
  return failed ? "error" : "pending";
}

/** Renders nothing: reads the conversation and the live row, and reports them. */
function PhoneConvData(p: {
  sid: string;
  /** The terminal of a VERIFIED session: its first turn has no capture yet, and the live tail can draw it. */
  verifiedTerm: string | undefined;
  onData: (d: ConvData) => void;
  /** Ask the server (again); joins a read that is already out. */
  askRef: MutableRefObject<(() => Promise<ReadStatus>) | null>;
}): null {
  const { data: res, isError, refetch } = useConversation(p.sid);
  const { rows } = useLiveSessions();
  const { askRef, onData, sid } = p;
  const row = rows.find((r) => r.session_id === sid);
  const firstTurnOf = row?.holder === "agent" ? p.verifiedTerm : undefined;
  useEffect(() => {
    askRef.current = async () => {
      const r = await refetch({ cancelRefetch: false });
      if (r.isError) return "error";
      const status = statusOf(r.data, false);
      return status === "none" && firstTurnOf !== undefined && (await tailShows(firstTurnOf, sid)) ? "ok" : status;
    };
    return () => {
      askRef.current = null;
    };
  }, [askRef, refetch, firstTurnOf, sid]);
  const status = statusOf(res, isError);
  const blocked = row?.blocked === true;
  const run = convRunState(row, true);
  useEffect(() => {
    onData({ status, blocked, run });
  }, [status, blocked, run, onData]);
  return null;
}

/**
 * The view's box: from the watch top down to `liveRow`, the first row that must stay visible. Pure over
 * measured rects: `screen` is the `.xterm-screen` rect, `watch` the watch rect.
 */
export function phoneConvBox(i: {
  watch: { top: number; height: number };
  screen: { top: number; height: number };
  rows: number;
  liveRow: number;
  /** The smallest whole view that is worth showing. */
  minViewPx: number;
}): { shape: PhoneConvShape; room: number } {
  const liveTop = i.screen.top - i.watch.top + (i.liveRow * i.screen.height) / i.rows;
  const room = Math.min(liveTop, i.watch.height);
  return { shape: room >= i.minViewPx ? "view" : room >= PHONE_CONV_BAR_PX ? "bar" : "none", room };
}

export interface PhoneConv {
  /** This terminal has a conversation to read: a bound session of a harness that keeps one, or the one the open view reads. */
  offered: boolean;
  /** The view is open (collapsed or out of sight for lack of room included). */
  open: boolean;
  /** The title-bar icon: open (now, or when the read that is out answers), or close. */
  toggle: () => void;
  /** Rendered as the last child of the watch div. */
  view: ReactNode;
  /** A manual drag: the operator is reading the terminal's history. */
  noteReading: () => void;
  /** False while the operator is reading history: the cursor follow must not snap to the bottom. */
  shouldSnap: () => boolean;
  /** The operator typed or sent: reading history is over, the follow may snap again. */
  noteKey: () => void;
}

export function usePhoneConvView(o: PhoneConvOpts): PhoneConv {
  const { term, watch, mode, harness, renderer, termId, presumed } = o;
  // A terminal whose view was open when the operator switched away opens it again.
  const [open, setOpen] = useState(() => readerWasOpen(termId));
  const boundSid = o.sid && harnessCaps(harness, renderer).conversation ? o.sid : undefined;
  const agentOnAlt = agentOnAltScreen(harness, renderer);
  // A binding that is lost while the view is open does not close it: it keeps the session it reads.
  const lastSid = useRef(boundSid);
  if (boundSid) lastSid.current = boundSid;
  const sid = boundSid ?? (open ? lastSid.current : undefined);
  const offered = sid !== undefined;
  const termRef = useRef<PhoneConvTerm | null>(null);
  // A partial fake (a test, a half-built Terminal) is no terminal to measure or pin.
  termRef.current =
    term && typeof term.onScroll === "function" && typeof term.scrollToBottom === "function" && term.buffer?.active ? term : null;

  const [data, setData] = useState<ConvData>(NO_DATA);
  const blockedRef = useRef(false);
  blockedRef.current = data.blocked;
  const askRef = useRef<(() => Promise<ReadStatus>) | null>(null);
  // Null unless the harness runs a `!` line as a shell command; a presumed or a lost binding is never ready.
  const runValue = useConvRunHost({ termId, harness, state: boundSid && !presumed ? data.run : "unknown" });

  const [geo, setGeo] = useState<Geo | null>(null);
  const geoRef = useRef<Geo | null>(null);
  /** How far the terminal is moved down now, on the wrapper that wears it (the grid and the input proxy in it). */
  const shiftRef = useRef<{ el: HTMLElement; px: number } | null>(null);
  /** The empty rows under the prompt that are believed; null before the first look. */
  const blankRef = useRef<number | null>(null);
  /** More empty rows than that: the least number seen since, and when it is believed. */
  const emptiedRef = useRef<{ rows: number; timer: number } | null>(null);
  /** A press is waiting for the read's answer. */
  const wantedRef = useRef(false);
  const readingRef = useRef(false);

  const close = useCallback((): void => {
    wantedRef.current = false;
    readingRef.current = false;
    rememberReader(termId, false);
    setOpen(false);
  }, [termId]);

  const toggle = (): void => {
    if (open) {
      close();
      return;
    }
    const show = (): void => {
      rememberReader(termId, true);
      setOpen(true);
    };
    if (data.status === "ok") {
      show();
      return;
    }
    // Nothing to read yet: this press asks (again), and the answer opens the view or says why not.
    if (wantedRef.current || !askRef.current) return;
    wantedRef.current = true;
    void askRef.current().then((status) => {
      if (!wantedRef.current) return;
      wantedRef.current = false;
      if (status === "ok") show();
      else toast.info(status === "none" ? PHONE_CONV_NO_CAPTURE_TEXT : PHONE_CONV_READ_FAILED_TEXT);
    });
  };
  // An answer that lands after this terminal is gone opens nothing and says nothing.
  useEffect(
    () => () => {
      wantedRef.current = false;
    },
    [],
  );
  useEffect(() => {
    if (mode === "read") close();
  }, [mode, close]);

  const noteReading = useCallback((): void => {
    readingRef.current = true;
  }, []);
  const shouldSnap = useCallback((): boolean => !readingRef.current, []);
  const noteKey = useCallback((): void => {
    readingRef.current = false;
  }, []);

  const shiftTo = useCallback((el: HTMLElement | null, px: number): void => {
    const cur = shiftRef.current;
    if (cur && (cur.el !== el || px === 0)) {
      cur.el.style.transform = "";
      shiftRef.current = null;
    }
    if (!el || px === 0 || shiftRef.current?.px === px) return;
    el.style.transform = `translateY(${px}px)`;
    shiftRef.current = { el, px };
  }, []);

  /**
   * Read the room there is now; without a laid-out screen there is nothing to say yet. `sync`: from an
   * animation frame, so the view and the terminal move in the frame that draws the rows that made them.
   * `believed`: the empty rows that stayed empty.
   */
  const measure = useCallback((how: { sync?: boolean; believed?: number } = {}): void => {
    const t = termRef.current;
    const screen = t?.element?.querySelector<HTMLElement>(".xterm-screen");
    if (!t || !watch || !screen) return;
    const watchRect = watch.getBoundingClientRect();
    const shown = screen.getBoundingClientRect();
    const { rows } = t;
    if (!(rows > 0 && watchRect.height > 0 && shown.height > 0)) return;
    // Where the screen stands without the shift.
    const screenRect = { top: shown.top - (shiftRef.current?.px ?? 0), height: shown.height };
    const kb = keyboardOpen();
    const buf = t.buffer.active;
    let box: { shape: PhoneConvShape; room: number };
    let why: string;
    let shift = 0;
    if (buf.type === "normal" || agentOnAlt) {
      const seen = blankRowsBelow(buf, rows);
      let blank = seen;
      if (how.believed !== undefined) blank = Math.min(seen, how.believed);
      else if (blankRef.current !== null && seen > blankRef.current) {
        blank = blankRef.current;
        if (emptiedRef.current) emptiedRef.current.rows = Math.min(emptiedRef.current.rows, seen);
        else {
          const timer = window.setTimeout(() => {
            const least = emptiedRef.current?.rows ?? 0;
            emptiedRef.current = null;
            measureRef.current({ believed: least });
          }, BLANK_SETTLE_MS);
          emptiedRef.current = { rows: seen, timer };
        }
      } else if (emptiedRef.current) {
        window.clearTimeout(emptiedRef.current.timer);
        emptiedRef.current = null;
      }
      blankRef.current = blank;
      const used = rows - blank;
      const cellPx = screenRect.height / rows;
      const topRow = promptTopRow(buf, used, blockedRef.current);
      const liveRow = topRow ?? used - (stripRowsFor({ rows: used, cursorY: buf.cursorY, topRow: null, dragged: null }) ?? used);
      // Down until the last row in use stands at the watch's bottom, never past the empty rows: the cursor
      // follow may hold the grid lifted or lowered already.
      const gap = watchRect.top + watchRect.height - (screenRect.top + used * cellPx);
      shift = Math.max(0, Math.round(Math.min(gap, blank * cellPx)));
      const fit = { watch: watchRect, rows, liveRow, minViewPx: kb ? PHONE_CONV_KB_MIN_PX : PHONE_CONV_MIN_PX };
      box = phoneConvBox({ ...fit, screen: { top: screenRect.top + shift, height: screenRect.height } });
      // Collapsed, the terminal is the operator's to scroll and stands where it always does.
      if (box.shape !== "view") {
        shift = 0;
        box = phoneConvBox({ ...fit, screen: screenRect });
      }
      why = blockedRef.current ? PHONE_CONV_QUESTION_TEXT : kb ? PHONE_CONV_KEYBOARD_TEXT : PHONE_CONV_NO_ROOM_TEXT;
    } else {
      // A full-screen program over the agent has no prompt row to end at: every row is its own.
      box = { shape: watchRect.height >= PHONE_CONV_BAR_PX ? "bar" : "none", room: 0 };
      why = PHONE_CONV_ALT_TEXT;
    }
    shiftTo(watch.querySelector<HTMLElement>(".kb-term-phone__wrap"), shift);
    const { shape } = box;
    const was = geoRef.current;
    const next: Geo = {
      shape,
      // Collapsed, the list stays laid out at the height it had, so it is back at its place.
      height: shape === "view" ? box.room : (was?.height ?? PHONE_CONV_MIN_PX),
      collapsed: shape === "view" ? null : why,
      termFontPx: t.options?.fontSize ?? null,
    };
    if (was && was.shape === shape && was.height === next.height && was.collapsed === next.collapsed && was.termFontPx === next.termFontPx) return;
    geoRef.current = next;
    if (how.sync) flushSync(() => setGeo(next));
    else setGeo(next);
  }, [watch, shiftTo, agentOnAlt]);
  const measureRef = useRef(measure);
  measureRef.current = measure;

  const showing = open && offered && mode === "watch";
  useLayoutEffect(() => {
    if (!showing) return;
    measure();
    return () => {
      if (emptiedRef.current) window.clearTimeout(emptiedRef.current.timer);
      emptiedRef.current = null;
      blankRef.current = null;
      shiftTo(null, 0);
    };
  }, [showing, term, measure, shiftTo]);
  // While open the box follows everything that moves the prompt or its room: the watch and the screen changing
  // size (the soft keyboard, a rotation, the font), the visual viewport, the program's output, a grid change,
  // full screen, a question coming or going, and the cursor follow lifting the grid (an inline style).
  useEffect(() => {
    const t = termRef.current;
    if (!showing || !t || !watch) return;
    let raf = 0;
    const schedule = (): void => {
      if (raf !== 0) return;
      raf = window.requestAnimationFrame(() => {
        raf = 0;
        measure({ sync: true });
      });
    };
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(schedule);
    ro?.observe(watch);
    const screen = t.element?.querySelector(".xterm-screen");
    if (screen) ro?.observe(screen);
    const wrap = watch.querySelector(".kb-term-phone__wrap");
    const lift = new MutationObserver(schedule);
    if (wrap) lift.observe(wrap, { attributes: true, attributeFilter: ["style"] });
    const vv = window.visualViewport;
    vv?.addEventListener("resize", schedule);
    document.addEventListener("fullscreenchange", schedule);
    const written = t.onWriteParsed?.(schedule);
    const resized = t.onResize?.(schedule);
    schedule();
    return () => {
      ro?.disconnect();
      lift.disconnect();
      vv?.removeEventListener("resize", schedule);
      document.removeEventListener("fullscreenchange", schedule);
      written?.dispose();
      resized?.dispose();
      window.cancelAnimationFrame(raf);
    };
  }, [showing, term, watch, measure, data.blocked]);
  // The keyboard's baseline is sampled while it is down: at mount and at every window resize.
  useEffect(() => {
    const sample = (): void => sampleKeyboardBaseline();
    sample();
    window.addEventListener("resize", sample);
    return () => window.removeEventListener("resize", sample);
  }, []);

  // Under the whole view the xterm stays at its bottom, so the strip is the live prompt. Collapsed, the
  // terminal is what the operator looks at and its history scrolls freely.
  const covering = showing && geo?.shape === "view";
  useEffect(() => {
    if (covering) readingRef.current = false;
  }, [covering]);
  useConvViewPin(termRef, covering, term);

  // Registered with the first measured box, never in the commit that mounts the panel: the Sheet's own watcher
  // is then the older one, and Back closes the view first.
  useCloseRequest(showing && geo !== null, close);

  const view: ReactNode =
    sid !== undefined ? (
      <>
        <PhoneConvData sid={sid} verifiedTerm={boundSid && !presumed ? termId : undefined} onData={setData} askRef={askRef} />
        {showing && geo ? (
          <div
            className="kb-term-phone__conv"
            data-testid="kb-term-phone-conv"
            data-shape={geo.shape}
            style={{ height: geo.shape === "view" ? geo.height : PHONE_CONV_BAR_PX }}
          >
            <ConvRunContext.Provider value={runValue}>
              <ConvView
                sid={sid}
                presumed={presumed}
                harness={harness}
                termId={termId}
                phone
                height={geo.height}
                collapsed={geo.collapsed}
                termFontPx={geo.termFontPx}
                onClose={close}
                onFocusTerm={NOTHING}
              />
            </ConvRunContext.Provider>
          </div>
        ) : null}
      </>
    ) : null;

  return { offered, open: open && offered, toggle, view, noteReading, shouldSnap, noteKey };
}
