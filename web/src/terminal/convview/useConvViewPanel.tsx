// CVVIEW - the Conversation view's wiring into the desktop terminal panel: the reader window.
//
// It opens and closes by the reader's own act only: the title bar's Conversation icon (or its More
// row), the view's own Close button, Esc while the keyboard is inside it. A terminal whose reader was
// open when it left the screen gets it back with the terminal (`readerMemory.ts`). No scroll, key typed
// in the terminal, question, capture state or lack of room opens or closes it.
//
// While it is open the live strip (the agent's prompt box, or the whole question it asks) stays visible
// and typeable underneath: the view takes what is left above it. With too little left, or a full-screen
// program on the alternate screen, the view is collapsed to its bar and comes back by itself. An agent that
// draws on the alternate screen itself (a full-screen omp) is no such program: its prompt is found there.
// Empty rows under the prompt (a young session) are not part of the strip: the terminal is moved down by
// them, past the edge of its box, so the prompt stands at the bottom and the room is the view's.
//
// "Fill the window" is the panel's own box over the window by CSS (`data-kb-reader="full"` on the panel root),
// not the page's full screen (`pageFullscreen.ts`), which it never starts: no grid is taken for it, and the page
// behind it is inert meanwhile (`coverPage.ts`). It hides the title bar, so the view's bar has the page's full
// screen button then; the end of the page's full screen shows the conversation in the pane, and what the reader
// chose stays stored. The xterm is never resized: the view is an absolutely positioned sibling
// of `.kb-term__view`, and only the font is refitted to the new box. While the terminal's box is not its
// own (`fitHeldRef`: the view is full screen, or its collapsed bar takes a part of the pane) the
// automatic fit is off; the end of that announces a layout change once, so a window resized meanwhile is
// followed then.
//
// This module imports no `@xterm/*` (the structural `PanelTerm` below is all it reads); the panel owns
// the Terminal and the handlers that need it (keys, wheel) and reads `coversRef`.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { tailShows } from "../../hooks/useConvTail";
import { useConversation } from "../../hooks/useConversation";
import { toast } from "../../lib/toast";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { focusBack } from "../barFocus";
import { coverPage } from "../coverPage";
import { announceLayout } from "../layoutSignal";
import { useTermRail } from "../rail/context";
import { useIsActivePane } from "../split/paneContext";
import { useTermFont } from "../termFont";
import type { ConvTerm } from "./convTerm";
import { convRunState, useConvRunHost } from "./ConvRun";
import type { ConvViewHandle, ConvViewProps } from "./ConvView";
import { getFull, prefs as convPrefs, setFull as storeFull, useConvViewPrefs } from "./convViewPrefs";
import { overlayBox } from "./overlayBox";
import { readerWasOpen, rememberReader } from "./readerMemory";
import { blankRowsBelow, MIN_STRIP_ROWS, promptTopRow, stripRowsFor } from "./stripRows";
import { useConvViewPin } from "./useConvViewPin";

/** The view shows while it has this much height (px): its bar, its footer and about five lines. */
export const CONV_MIN_VIEW_PX = 200;
export const CONV_HINT_TEXT = "Conversation view: not available yet (no capture for this terminal)";
export const CONV_READ_FAILED_TEXT = "Could not read the conversation. Try again.";
/**
 * Rows that fill are followed in the same frame; rows that empty only once they stayed empty this long
 * (ms): a program that repaints its screen in two writes clears them for a moment.
 */
const BLANK_SETTLE_MS = 150;
/** Why only the bar shows. */
export const READER_ALT_SCREEN_TEXT = "A full-screen program has the terminal. The conversation comes back when it ends.";
export const READER_NO_ROOM_TEXT = "The prompt needs the room. The conversation comes back when there is space above it.";
export const READER_QUESTION_TEXT = "The question needs the room. The conversation comes back after you answer.";

/** What the panel's Terminal offers beyond the pin's structural slice. */
export interface PanelTerm extends ConvTerm {
  focus(): void;
  /** Send text to the program as if it was typed. */
  input(text: string): void;
  /** After every parsed write, at most once per frame: a prompt or a question may have changed its height. */
  onWriteParsed(cb: () => void): { dispose(): void };
  onResize(cb: () => void): { dispose(): void };
}

interface Geometry {
  height: number;
  stripRows: number;
  cellPx: number;
  maxStrip: number;
  /** The empty rows at the bottom the terminal is moved down by. */
  blankRows: number;
  collapsed: string | null;
}

/** The host offset at which a grid taller than its box (cropped, it scrolls inside) shows its last row; 0 when it fits. */
const bottomOffset = (term: PanelTerm, host: HTMLElement): number => Math.max(0, (term.element?.offsetHeight ?? 0) - host.clientHeight);

/** The same for the terminal by itself: a young session has only empty rows down there, so its last row in use. */
const restOffset = (term: PanelTerm, host: HTMLElement): number => {
  const bottom = bottomOffset(term, host);
  const buf = term.buffer.active;
  if (bottom === 0 || buf.type !== "normal") return bottom;
  return Math.max(0, bottom - (blankRowsBelow(buf, term.rows) * (term.element?.offsetHeight ?? 0)) / term.rows);
};

const GEOMETRY_KEYS = ["height", "stripRows", "cellPx", "maxStrip", "blankRows", "collapsed"] as const;

export interface ConvPanelOpts {
  termRef: RefObject<PanelTerm | null>;
  hostRef: RefObject<HTMLElement | null>;
  paneRef: RefObject<HTMLElement | null>;
  /** The Terminal instance (state): a change re-binds the listeners. */
  termInst: unknown;
  isMobile: boolean;
  harness: string;
  /** The alternate screen is the agent's own (`agentOnAltScreen`): its prompt is at the bottom there too. */
  agentOnAlt: boolean;
  termId: string;
  liveRows: readonly LiveStatusRow[];
  /** What the view's bar says of the terminal while the title bar is out of sight. */
  phase: string;
  needsYou: boolean;
  working: boolean;
  /** The panel's one status sentence path (a chip over the view that clears itself). */
  say: (message: string) => void;
  /** The view just opened by the reader's own act. */
  onOpened: () => void;
  handleRef: RefObject<ConvViewHandle | null>;
  /** The view covers the terminal's upper part now (open and not collapsed): read by handlers created once per Terminal. */
  coversRef: { current: boolean };
  /** The terminal's box is not its own now (full screen, or collapsed): no automatic fit. */
  fitHeldRef: { current: boolean };
  /** The page's full screen (`useFullscreen`), for the view's bar while it is over the title bar. */
  page: { on: boolean; toggle: () => void; keys: string | undefined };
}

export function useConvViewPanel(o: ConvPanelOpts) {
  const rail = useTermRail();
  const boundSid = rail.sid || undefined;
  // A binding that is lost while the view is open does not close it: it keeps the session it reads.
  const lastSid = useRef(boundSid);
  if (boundSid) lastSid.current = boundSid;
  const sid = boundSid ?? lastSid.current;
  const { termRef, hostRef, paneRef, termInst, isMobile, say, handleRef, termId, harness } = o;
  const strip = useConvViewPrefs().strip;
  // The text follows the size the reader chose for the terminal, not the font a fit made of it: that one
  // is another in the pane and full screen.
  const termFontPx = useTermFont();

  // "asked": the reader pressed the icon and the conversation read has not answered yet.
  const [state, setState] = useState<"closed" | "asked" | "open">(() => (!isMobile && readerWasOpen(termId) ? "open" : "closed"));
  // Full screen is for one terminal: beside another one, only the active pane covers the page. A pane that is
  // not the active one any more (or comes back as the other one) shows its conversation in the pane, and goes
  // on doing so; what the reader chose stays stored.
  const inActivePane = useIsActivePane();
  const activeRef = useRef(inActivePane);
  activeRef.current = inActivePane;
  const [full, setFull] = useState(() => inActivePane && getFull());
  if (full && !inActivePane) setFull(false);
  // The end of the page's full screen gives the page back, not the view over it.
  const { on: pageFull, keys: pageKeys } = o.page;
  const [pageFullWas, setPageFullWas] = useState(pageFull);
  if (pageFullWas !== pageFull) {
    setPageFullWas(pageFull);
    if (!pageFull && full) setFull(false);
  }
  // The phone layout takes the terminal over: the desktop reader is over, and does not come back with it.
  if (isMobile && state !== "closed") {
    setState("closed");
    rememberReader(termId, false);
  }
  const open = state === "open" && !isMobile && termInst !== null && sid !== undefined;

  const live = sid ? o.liveRows.find((r) => r.session_id === sid) : undefined;
  const blocked = live?.blocked === true;
  // RUN: null unless the harness runs a `!` line as a shell command; a presumed or a lost binding is never
  // ready: the row of the session the view still reads may be another terminal's.
  const run = useConvRunHost({ termId, harness, state: convRunState(live, !!boundSid && !rail.presumed) });

  /** How far the terminal is moved down now (px), on the element of the Terminal that wears it. */
  const shift = useRef<{ el: HTMLElement; px: number } | null>(null);
  const shiftTo = (px: number): void => {
    const el = termRef.current?.element;
    if (shift.current && (shift.current.el !== el || px === 0)) {
      shift.current.el.style.transform = "";
      shift.current = null;
    }
    if (!el || px === 0 || shift.current?.px === px) return;
    el.style.transform = `translateY(${px}px)`;
    shift.current = { el, px };
  };
  // The least number of empty rows seen since they grew, and when that is believed.
  const emptied = useRef<{ rows: number; timer: number } | null>(null);
  const settleBlank = (seen: number, was: number | null): number => {
    if (was === null || seen <= was) {
      if (emptied.current) window.clearTimeout(emptied.current.timer);
      emptied.current = null;
      return seen;
    }
    if (emptied.current === null) {
      const timer = window.setTimeout(() => {
        const rows = emptied.current?.rows ?? 0;
        emptied.current = null;
        recomputeRef.current({ believed: rows });
      }, BLANK_SETTLE_MS);
      emptied.current = { rows: seen, timer };
    } else emptied.current.rows = Math.min(emptied.current.rows, seen);
    return was;
  };

  /** The geometry the view has right now. `was` = the one it had; kept while the terminal is not laid out. */
  const measure = (was: Geometry | null, believed: number | null): Geometry | null => {
    const term = termRef.current;
    const pane = paneRef.current;
    const host = hostRef.current;
    const screen = host?.querySelector<HTMLElement>(".xterm-screen");
    if (!term || !pane || !host || !screen) return was;
    const { rows } = term;
    const paneRect = pane.getBoundingClientRect();
    const shown = screen.getBoundingClientRect();
    if (!(rows > 0) || !(paneRect.height > 0) || !(shown.height > 0)) return was;
    // Where the screen stands without the shift, with the host at its bottom.
    const screenRect = { top: shown.top - (shift.current?.px ?? 0) + host.scrollTop - bottomOffset(term, host), height: shown.height };
    const buf = term.buffer.active;
    const collapse = (why: string): Geometry =>
      was
        ? { ...was, blankRows: 0, collapsed: why }
        : { height: paneRect.height / 2, stripRows: MIN_STRIP_ROWS, cellPx: screenRect.height / rows, maxStrip: rows, blankRows: 0, collapsed: why };
    if (buf.type !== "normal" && !o.agentOnAlt) return collapse(READER_ALT_SCREEN_TEXT);
    // The collapsed bar takes its height from the terminal, whose font is smaller for it. What counts is
    // the room there will be once the bar gives that back: the cell can grow by as much as its host does.
    const folded = was !== null && was.collapsed !== null;
    const cellPx = (screenRect.height / rows) * (folded && host.clientHeight > 0 ? paneRect.height / host.clientHeight : 1);
    const seen = blankRowsBelow(buf, rows);
    // The least count of one wait may be older than the last write: what is still more waits once more.
    const blankRows = settleBlank(seen, believed ?? (was && !folded ? was.blankRows : null));
    // The strip is counted up from the last row in use: the ones under it are out of sight.
    const used = rows - blankRows;
    const topRow = promptTopRow(buf, used, blocked);
    const floorRows = topRow === null ? 0 : used - topRow;
    const stripRows = stripRowsFor({ rows: used, cursorY: buf.cursorY, topRow, dragged: strip, minViewRows: 0 }) ?? used;
    const box = overlayBox({
      paneRect,
      // Folded, the terminal has moved down under the bar: it will stand at the pane's bottom again.
      screenRect: folded ? { top: paneRect.top + paneRect.height - rows * cellPx, height: rows * cellPx } : screenRect,
      rows,
      stripRows,
      minViewPx: CONV_MIN_VIEW_PX,
      // One row more to come back than to stay, so a box at the limit does not flicker.
      floorRows: floorRows + (folded ? 1 : 0),
    });
    if (!box) return collapse(blocked ? READER_QUESTION_TEXT : READER_NO_ROOM_TEXT);
    const fits = Math.floor((paneRect.height - CONV_MIN_VIEW_PX) / cellPx);
    return {
      height: box.height,
      stripRows,
      cellPx,
      maxStrip: Math.max(stripRows, Math.min(Math.floor(used / 2), fits)),
      blankRows,
      collapsed: null,
    };
  };
  const [geo, setGeo] = useState<Geometry | null>(null);
  const geoRef = useRef<Geometry | null>(null);
  /** The heights (grid, host) the terminal under the collapsed bar was last placed for. */
  const placedFor = useRef("");
  /**
   * Measure and apply. `sync`: from an animation frame, so the view and the terminal move in the frame
   * that draws the rows that made them. `believed`: the empty rows that stayed empty.
   */
  const recompute = (how: { sync?: boolean; believed?: number } = {}): void => {
    const was = geoRef.current;
    const next = measure(was, how.believed ?? null);
    const host = hostRef.current;
    const term = termRef.current;
    // While the view covers it, the terminal stands at its bottom. Any other offset is the browser's (it
    // brings the text cursor into view) and would hide a part of the strip. Collapsed, a grid that fits has
    // none either (the old one stays behind when the font shrinks: xterm's scrollbar keeps its former
    // height, so the host can still scroll), and one that does not is at its bottom after each new size;
    // in between the offset is the reader's.
    if (host && term && next) {
      const boxes = `${term.element?.offsetHeight ?? 0}/${host.clientHeight}`;
      const top = next.collapsed === null ? bottomOffset(term, host) : restOffset(term, host);
      const place = next.collapsed === null || bottomOffset(term, host) === 0 || placedFor.current !== boxes;
      placedFor.current = boxes;
      if (place && Math.abs(host.scrollTop - top) >= 1) host.scrollTop = top;
    }
    shiftTo(next && next.collapsed === null ? Math.round(next.blankRows * next.cellPx) : 0);
    if (was && next && GEOMETRY_KEYS.every((k) => was[k] === next[k])) return;
    geoRef.current = next;
    if (how.sync) flushSync(() => setGeo(next));
    else setGeo(next);
  };
  const recomputeRef = useRef(recompute);
  recomputeRef.current = recompute;
  const shiftToRef = useRef(shiftTo);
  shiftToRef.current = shiftTo;
  useEffect(
    () => () => {
      if (emptied.current) window.clearTimeout(emptied.current.timer);
      emptied.current = null;
    },
    [],
  );
  // The terminal outlives this panel: it is given back where it was found.
  useLayoutEffect(() => () => shiftToRef.current(0), []);

  const collapsed = geo?.collapsed ?? null;
  const covers = open && geo !== null && collapsed === null;
  o.coversRef.current = covers;
  useConvViewPin(termRef, covers, termInst);
  const fitHeld = open && (full || collapsed !== null);
  o.fitHeldRef.current = fitHeld;
  // The grid may follow the window again: nothing else tells it that the box it has now is the page's.
  const fitWasHeld = useRef(false);
  useLayoutEffect(() => {
    if (fitWasHeld.current && !fitHeld) announceLayout("reader", termId);
    fitWasHeld.current = fitHeld;
  }, [fitHeld, termId]);

  // Measured before the first paint, and again once the panel wears its new box (`shown`: the first
  // measure is what renders the view, and with it the attribute that maximises the panel).
  const shown = geo !== null;
  useLayoutEffect(() => {
    if (open) recomputeRef.current();
    else {
      if (emptied.current) window.clearTimeout(emptied.current.timer);
      emptied.current = null;
      shiftToRef.current(0);
      geoRef.current = null;
      setGeo(null);
    }
  }, [open, full, shown, strip, blocked, termInst, o.agentOnAlt]);
  // Uncovered, a terminal taller than its box is still at its bottom: where a young session has only
  // empty rows. Its last row in use is brought to the bottom once; from there the reader scrolls it.
  const covered = useRef(false);
  useLayoutEffect(() => {
    const host = hostRef.current;
    const term = termRef.current;
    if (covered.current && !covers && host && term && term.buffer.active.type === "normal") host.scrollTop = restOffset(term, host);
    covered.current = covers;
  }, [covers, hostRef, termRef]);
  // While open the box follows every refit, font change and window change, and the prompt or the
  // question growing and shrinking under it.
  useEffect(() => {
    // `termInst` is the re-bind key; the Terminal itself is read from the ref.
    const term = termRef.current;
    if (!open || !term) return;
    let raf = 0;
    const schedule = (): void => {
      if (raf) return;
      raf = window.requestAnimationFrame(() => {
        raf = 0;
        recomputeRef.current({ sync: true });
      });
    };
    const ro = new ResizeObserver(schedule);
    const screen = hostRef.current?.querySelector<HTMLElement>(".xterm-screen");
    if (screen) ro.observe(screen);
    if (hostRef.current) ro.observe(hostRef.current);
    if (paneRef.current) ro.observe(paneRef.current);
    const host = hostRef.current;
    host?.addEventListener("scroll", schedule, { passive: true });
    const parsed = term.onWriteParsed(schedule);
    const resized = term.onResize(schedule);
    return () => {
      ro.disconnect();
      host?.removeEventListener("scroll", schedule);
      parsed.dispose();
      resized.dispose();
      if (raf) window.cancelAnimationFrame(raf);
    };
  }, [open, termInst, termRef, hostRef, paneRef]);

  // One sentence is said once: in the status line, which stands at the top of the pane, while that is in
  // the window; else in a toast.
  const tell = useCallback(
    (why: string): void => {
      const pane = paneRef.current?.getBoundingClientRect();
      if (pane && pane.height > 0 && pane.top >= 0 && pane.top < window.innerHeight) say(why);
      else toast.info(why);
    },
    [paneRef, say],
  );

  // Every press asks again, unless a conversation is held already: only the answer to this press opens
  // the view or says why not (an earlier "none" or failure says nothing of now).
  const asking = state === "asked" && termInst !== null;
  const query = useConversation(asking ? sid : undefined);
  const queryRef = useRef(query);
  queryRef.current = query;
  // The first turn has no capture yet. While the agent of a verified session is at it, the live tail draws it.
  const firstTurn = useRef(false);
  firstTurn.current = boundSid !== undefined && !rail.presumed && live?.holder === "agent";
  const { onOpened } = o;
  useEffect(() => {
    if (!asking) return;
    let live = true;
    const show = (): void => {
      setState("open");
      rememberReader(termId, true);
      onOpened();
      // The answer may be late: a reader who is in the other pane by now keeps the keyboard there.
      if (activeRef.current) termRef.current?.focus();
    };
    const { data, refetch } = queryRef.current;
    if (data?.kind === "ok") show();
    else
      // Joins the read this press may have started already.
      void refetch({ cancelRefetch: false }).then(async (r) => {
        if (!live) return;
        const shows = !r.isError && (r.data?.kind === "ok" || (firstTurn.current && sid !== undefined && (await tailShows(termId, sid))));
        if (!live) return;
        if (shows) {
          show();
          return;
        }
        setState("closed");
        tell(r.isError ? CONV_READ_FAILED_TEXT : CONV_HINT_TEXT);
      });
    return () => {
      live = false;
    };
  }, [asking, sid, termId, onOpened, tell, termRef]);

  const close = (): void => {
    if (state === "closed") return;
    setState("closed");
    rememberReader(termId, false);
    termRef.current?.focus();
  };
  const toggle = (): void => {
    if (state !== "closed") {
      close();
      return;
    }
    if (!sid) {
      tell(CONV_HINT_TEXT);
      return;
    }
    setFull(getFull());
    setState("asked");
  };
  const switchFull = (next: boolean): void => {
    setFull(next);
    storeFull(next);
  };
  const openFind = (): void => {
    if (collapsed !== null) say(collapsed);
    else handleRef.current?.openFind();
  };

  // The view's props keep their identity while their inputs do: the panel re-renders on every terminal
  // state change, and a new object or callback each time would defeat the memo on `<ConvView>`. The
  // callbacks go through a ref that always holds the current render's.
  const acts = useRef({ close, switchFull, pageToggle: o.page.toggle });
  acts.current = { close, switchFull, pageToggle: o.page.toggle };
  const onStripRows = useCallback((n: number): void => convPrefs.setStrip(n), []);
  const onClose = useCallback((): void => acts.current.close(), []);
  const onFull = useCallback((next: boolean): void => acts.current.switchFull(next), []);
  /** The page's full screen was left with the view's own button, which had the focus and goes with it. */
  const leftFromBar = useRef(false);
  const onPageFull = useCallback((): void => {
    leftFromBar.current = (document.activeElement?.closest('[data-testid="convview-page-full"]') ?? null) !== null;
    acts.current.pageToggle();
  }, []);
  const onFocusTerm = useCallback((): void => termRef.current?.focus(), [termRef]);
  const onType = useCallback(
    (text: string): void => {
      termRef.current?.focus();
      termRef.current?.input(text);
    },
    [termRef],
  );
  const presumed = !!rail.presumed;
  const { phase, needsYou, working } = o;
  const view = useMemo<ConvViewProps | null>(
    () =>
      open && geo && sid
        ? {
            sid,
            presumed,
            harness,
            termId,
            height: geo.height,
            collapsed: geo.collapsed,
            termFontPx,
            stripRows: geo.stripRows,
            cellPx: geo.cellPx,
            maxStripRows: geo.maxStrip,
            onStripRows,
            full,
            onFull,
            pageFull,
            onPageFull,
            pageKeys,
            phase,
            needsYou,
            working,
            onClose,
            onFocusTerm,
            onType,
          }
        : null,
    [open, geo, sid, presumed, harness, termId, termFontPx, full, pageFull, pageKeys, phase, needsYou, working, onStripRows, onFull, onPageFull, onClose, onFocusTerm, onType],
  );

  // The attribute that maximises the panel is on it by the time this runs.
  const coversWindow = view?.full === true;
  useLayoutEffect(() => {
    const panel = coversWindow ? paneRef.current?.closest('[data-kb-reader="full"]') : null;
    if (!panel) return;
    const uncover = coverPage(panel);
    // The keyboard was on the page that is covered now, or nowhere: the terminal gets it. A dialog above the
    // panel keeps it, and a touch device gets no soft keyboard that nobody asked for.
    const at = document.activeElement;
    const lost = at === null || at === document.body || at.closest("[inert]") !== null;
    if (lost && window.matchMedia?.("(pointer: coarse)").matches !== true) termRef.current?.focus();
    return uncover;
  }, [coversWindow, paneRef, termRef]);
  // The title bar is back with the same button: that one has the focus then, not the page.
  useLayoutEffect(() => {
    if (pageFull) return;
    const mine = leftFromBar.current;
    leftFromBar.current = false;
    if (!mine || (document.activeElement !== null && document.activeElement !== document.body)) return;
    focusBack(paneRef.current?.closest('[data-testid="kb-terminal"]') ?? null, "kb-term-fullscreen");
  }, [pageFull, paneRef]);

  return {
    /** The reader is open (collapsed included). */
    open,
    /** The Conversation icon and its More row: open it, or close it. */
    toggle,
    close,
    /** The panel's Find while the reader is open: the reader's own find. */
    openFind,
    /** RUN: the value of `ConvRunContext` around `<ConvView>` (null = Run is not offered). */
    run,
    /** The props of `<ConvView>` while it is open, else null. */
    view,
  };
}
