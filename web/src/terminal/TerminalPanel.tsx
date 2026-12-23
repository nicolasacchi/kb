// T14 — the desktop terminal panel for `/sessions/:sid`.
//
// Lazy chunk: this module (and only this one) imports `@xterm/*` and
// `@xterm/xterm/css/xterm.css`; it is fetched only after the user
// clicks "Open terminal" (see `TerminalPanel.lazy.ts`). The terminal
// is built from the Profile frame (never constants), the Unicode
// graphemes width table activates before the first write, and the
// stream/connection machine (`session.ts`) drives join/resume against
// `GET /api/terms/{id}/ws?ticket=&from=`.
//
// Reply guards (`replyGuards.ts`) ensure no terminal query is ever
// answered by the browser. FUTERMFIT: the panel fits the whole grid by font
// size (both axes, `fitHost.ts`).
// `take-size` comes from an explicit Fit click or a text-size step; from the
// reader entering or leaving full screen in this window (and closing from it);
// once from launching the terminal from this window; and, while the web owns
// the grid or nobody does, from the reader resizing the window, opening,
// closing or shrinking the side panels, and once when a terminal is opened or
// switched to in this window. Focusing a terminal never takes the grid, a
// reconnect does not, and nothing that merely moves the view (a banner, the
// find bar, the status chip) does.
// (All but the two clicks run the same Fit by themselves, `GridControls.tsx`; every
// change of the box also refits the FONT, as before, capped no lower than the text
// size the grid is planned at (`termFont.ts`). "Release grid" is a click too.)
// `sizechanged` updates the chip and the caption. No `focus()` on mount
// (click focuses), no global key handler; an Escape typed in the terminal is
// always the agent's, except the one that disarms Run or Run here
// (`convview/ConvExec.tsx`).
// FUTERMFULL: full screen (`fullscreen.ts`: native where Esc can stay with the
// terminal, else a maximised overlay; entering and leaving it fit the grid to
// the new box when the grid may be taken without asking), the typing/click-to-type
// chip, Ctrl/Cmd+C copies only with a selection (else ^C), http(s) links open on
// Ctrl/Cmd-click, and Jump to latest while scrolled up.
//
// T17 — on a phone (`usePhonePanel()`) the SAME terminal, socket and
// reconnect state render through `PhoneTerminal` inside a `Sheet`. The
// instance lives here, above the mobile/desktop switch, so a rotation
// across the breakpoint re-parents the xterm element and never
// reconnects or re-seeds. A terminal created on a phone gets the DOM
// renderer only (no WebGL addon: context loss and memory pressure on
// phones, and a real phone GPU is untested), a 20,000-line scrollback
// cap and the persisted phone font; it stays that way if the viewport
// later grows (no mid-session addon load).

import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type RefObject } from "react";
import { useWheelRouting } from "./useScrollPin";
import { altStateOf, attachAltState, type AltHandle } from "./altState";
import { scrollKey, type WheelTerm } from "./termWheel";
import { useQueryClient } from "@tanstack/react-query";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { usePhonePanel } from "../hooks/useIsMobile";
import { useSheetHistory } from "./phone/useSheetHistory";
import { Terminal, type IFunctionIdentifier } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { ImageAddon } from "@xterm/addon-image";
import { WebglAddon } from "@xterm/addon-webgl";
import { UnicodeGraphemesAddon } from "@xterm/addon-unicode-graphemes";
import { TermSession, type SessionState } from "./session";
import { mintOrTake } from "./ticketStash";
import { toast } from "../lib/toast";
import { installReplyGuards } from "./replyGuards";
import { profileMatchesBundle } from "./pins";
import { FIT_MAX_FULL, FIT_MAX_INLINE, FIT_MIN_FULL, FIT_MIN_INLINE } from "./fit";
import { GRID_FOLLOW_MS, MISMATCH_WHY, fitAttention, mismatchSentence, settleFit, settledSlack, type PanelFit } from "./fitMismatch";
import { fitHostNow, fitInputs, gridWidth, referenceCell, writeFitSlack } from "./fitHost";
import { createFitter, type Fitter } from "./fitter";
import { readTermFont, useTermFont } from "./termFont";
import { scrollPanelIntoView } from "./viewport";
import { measureCellRatio } from "./cellProbe";
import { fontGate, TERM_FONT_FAMILY } from "./fonts";
import { readTheme } from "./theme";
import { useGridActions } from "./GridControls";
import { useConfirmOptional } from "../components/ConfirmProvider";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import type { MenuItem } from "@kb/ui/Menu";
import type { LiveStatusRow } from "../api/sessions";
import { BAR_GUIDE, END_VERB, FONT_RESET_VERB, VERBS_GROUP, VIEW_GROUP, endLabel, type MoreVerb } from "./moreVerbs";
import { chipText, trustedOwner } from "./gridOwner";
import { CROPPED_DESKTOP_HINT, CROPPED_LABEL } from "./cropHint";
import type { WindowMeasure } from "./fitWindow";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { attachGfx, type GfxHandle, type OpenPicture } from "./gfx";
import { Lightbox } from "./Lightbox";
import { countHits, findNext, FIND_START, type FindHit } from "./find";
import { useFullscreen } from "./useFullscreen";
import { useTerminalPaste } from "./useTerminalPaste";
import { clipboardAction, inputLabel, scrolledUp } from "./input";
import { linksAtRow, openExternal, openInApp, isMacLike, linkHint } from "./links";
import { idLinksAtRow, type IdLinkCtx } from "./idLinks";
import { useIdLinkDispatch } from "./useIdLinkGate";
import { LINK_DEFER_MS, shouldOpenLink } from "./linkClick";
import { useTerms } from "./useTerms";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../hooks/useLiveSessions";
import { cwdBase } from "../components/TermControls";
import { statusChips, withRendererChip } from "./statusChips";
import { CONV_FULLSCREEN_REASON } from "./harnessCaps";
import { EXPAND_BYTES, EXPAND_TITLE, expandState } from "./expandKey";
import { TermHeader, type BarAct } from "./TermHeader";
import { FindNote } from "./FindNote";
import { LEAVE_HINT, focusBack, focusTerminal, inTerminal, isLeaveKey, leaveTerminal } from "./barFocus";
import { TermStateOverlay, announceText, overlayKind } from "./TermStateOverlay";
import { initialInputDelivered, initialInputText, markInitialInputDelivered } from "./initialInput";
import type { ImageDefFrame, ProfileFrame } from "./wire";
import type { TerminalPanelProps } from "./TerminalPanel.lazy";
import { osc52ClipboardText, tryWriteClipboardText, writeClipboardText } from "./clipboard";
import { PhoneTerminal, attachTerm, type PhoneMode } from "./phone/PhoneTerminal";
import { DriveDock } from "./phone/DriveDock";
import { terminalOwnsEscape } from "./phone/escape";
import { readFont } from "./phone/fontSteps";
import { readScreenReader, writeScreenReader } from "./screenReaderPref";
import { scrollbackFor } from "./phone/scrollback";
import { bindNetworkKicks } from "./networkKicks";
import { bellNeedsAttention, sanitizeOscTitle } from "../lib/termAttention";
import { createPortal } from "react-dom";
import { ConvRunContext } from "./convview/ConvRun";
import { ConvView, type ConvViewHandle } from "./convview/ConvView";
import { convCopyAction, selectionInsideView } from "./convview/convCopy";
import { wheelDeltaPx } from "./convview/convState";
import { readerMove } from "./convview/readerKeys";
import { useConvViewPanel, type PanelTerm } from "./convview/useConvViewPanel";
import { useCoveredNeeds } from "./needs/useCoveredNeeds";
import "./terminal.css";

const TRANSIENT_MS = 2_000;
/** The status sentence (an overlay chip, never a row) clears itself this long after the last one. */
const STATUS_CLEAR_MS = 8_000;
/** One `["terms"]` refetch this long after the last grid-change frame (W1). */
const TERMS_REFRESH_MS = 300;
/** Verification passes run this long after a fit, once the renderer has painted. */
const FIT_SETTLE_MS = 60;

/** e2e seam: `container.__kbTerm` exposes the live instance (no window global). */
type TermSeam = HTMLElement & { __kbTerm?: Terminal };

/**
 * TERMPERF: the stream-state fields a render reads, which is every field but `applied` (the byte
 * offset, which moves with every data frame and only feeds `data-kb-term-offset`). A field added to
 * `SessionState` does not compile here until it is named.
 */
const RENDERED_STATE = Object.keys({
  phase: true,
  epoch: true,
  resets: true,
  gaps: true,
  attempt: true,
  caption: true,
  exitCode: true,
  blockedReason: true,
} satisfies Record<Exclude<keyof SessionState, "applied">, true>) as Array<Exclude<keyof SessionState, "applied">>;

/** Whether `next` differs from `prev` in `applied` at most: nothing a render shows has changed. */
function onlyOffsetMoved(prev: SessionState, next: SessionState): boolean {
  for (const k of RENDERED_STATE) if (prev[k] !== next[k]) return false;
  return true;
}

const OFFSET_ATTR = "data-kb-term-offset";
function setOffsetAttr(el: HTMLElement | null, value: string): void {
  if (el && el.getAttribute(OFFSET_ATTR) !== value) el.setAttribute(OFFSET_ATTR, value);
}

/** xterm 6 parser params are `(number | number[])[]` (nested arrays are
 *  sub-parameters); the reply-guard seam works on a flat `number[]`. */
function flattenParams(params: (number | number[])[]): number[] {
  const out: number[] = [];
  for (const p of params) {
    if (Array.isArray(p)) out.push(...p);
    else out.push(p);
  }
  return out;
}

export function TerminalPanel(props: TerminalPanelProps) {
  const isMobile = usePhonePanel();
  const isMobileRef = useRef(isMobile);
  isMobileRef.current = isMobile;
  // Whether the live terminal was created for a phone (renderer, scrollback).
  const createdPhoneRef = useRef(false);
  const [detent, setDetent] = useState<Detent>("full");
  const [phoneMode, setPhoneMode] = useState<PhoneMode>("watch");
  const [termInst, setTermInst] = useState<Terminal | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const phoneHostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const paneRef = useRef<HTMLDivElement | null>(null);
  // CVVIEW: whether the Conversation view covers the terminal lives in a ref too, because the
  // terminal's own handlers (keys, data, wheel) are created once per Terminal.
  const convOpenRef = useRef(false);
  const convHandleRef = useRef<ConvViewHandle | null>(null);
  /** The terminal's box is not its own (the view is full screen, or collapsed): the automatic fit waits. */
  const convFitHeldRef = useRef(false);
  const sessionRef = useRef<TermSession | null>(null);
  const lastTypedRef = useRef(0);
  // T18 — the viewer id the tap's hello named for THIS socket (the Drive layer reports it on its REST input calls).
  const [viewer, setViewer] = useState<string | null>(null);
  const [state, setState] = useState<SessionState>({
    phase: "connecting",
    epoch: null,
    applied: 0,
    resets: 0,
    gaps: 0,
    attempt: 0,
    caption: "connecting",
    exitCode: null,
    blockedReason: null,
  });
  // TERMPERF: the session reports a state with every data frame, and all that moved then is `applied`.
  // The newest state lives in this ref; `state` (what render reads) follows it only when another field
  // changed, so `state.applied` is the offset of that moment and nothing may read it. The offset
  // attribute is never rendered: it is written on the element that carries it (the desktop host, the
  // phone view's viewport), like `markFit`, when the element mounts and on every state after.
  const streamRef = useRef(state);
  const phoneStreamElRef = useRef<HTMLElement | null>(null);
  const bindHost = useCallback((el: HTMLDivElement | null): void => {
    hostRef.current = el;
    setOffsetAttr(el, String(streamRef.current.applied));
  }, []);
  const bindPhoneStreamEl = useCallback((el: HTMLElement | null): void => {
    phoneStreamElRef.current = el;
    setOffsetAttr(el, String(streamRef.current.applied));
  }, []);
  const markOffset = (): void => {
    const v = String(streamRef.current.applied);
    setOffsetAttr(hostRef.current, v);
    setOffsetAttr(phoneStreamElRef.current, v);
  };
  const [grid, setGrid] = useState<{ cols: number; rows: number } | null>(null);
  // FUTERMFIT — the last fit (font and crop, for the chip and the hint; and what the last SETTLED
  // fit left around the grid, for the Fit icon's mismatch mark), the
  // in-panel status line, and the profile palette the theme re-read starts from.
  const [fit, setFit] = useState<PanelFit | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const profileThemeRef = useRef<unknown>(null);
  const gridRef = useRef<{ cols: number; rows: number } | null>(null);
  const [scrollback, setScrollback] = useState(0);
  const [widthActive, setWidthActive] = useState(false);
  const [transient, setTransient] = useState<string | null>(null);
  // FUTERMATTN: the program's own OSC 0/2 title, sanitized (text only), and the bell hook.
  const [progTitle, setProgTitle] = useState("");
  const onBellRef = useRef(props.onBell);
  onBellRef.current = props.onBell;
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findNote, setFindNote] = useState("");
  const findHitRef = useRef<FindHit>({ ...FIND_START });
  // FUTERMFULL — the panel element (state, so the full-screen control binds once it exists),
  // whether the terminal has focus, whether the view is scrolled up, and the
  // refit the full-screen change asks for.
  const [panelEl, setPanelEl] = useState<HTMLDivElement | null>(null);
  // SCROLLPIN: a wheel over the panel's chrome scrolls the terminal (xterm owns its own element).
  // ALTSCREEN1: the adapter adds what a full-screen program needs (its mouse state, a way to send reports).
  const altRef = useRef<AltHandle | null>(null);
  const altHintedRef = useRef(false);
  const getWheelTerm = useCallback((): WheelTerm | null => {
    const t = termRef.current;
    if (!t) return null;
    return {
      rows: t.rows,
      cols: t.cols,
      element: t.element,
      scrollLines: (n) => t.scrollLines(n),
      altState: () => altStateOf(t),
      sendInput: (d) => {
        const ok = sessionRef.current?.sendInput(d) ?? false;
        if (ok) lastTypedRef.current = Date.now();
        return ok;
      },
    };
  }, []);
  useWheelRouting(panelEl, getWheelTerm);
  const [focused, setFocused] = useState(false);
  const [behind, setBehind] = useState(false);
  const fullRef = useRef(false);
  const refitRef = useRef<(() => void) | null>(null);
  // `useGridActions().leaveThen`, for `closePanel` (declared before the hook runs), and whether a
  // close is waiting on it.
  const leaveThenRef = useRef<((done: () => void) => void) | null>(null);
  const leavingRef = useRef(false);
  const fs = useFullscreen(panelEl, props.termId, {
    onChange: (on) => {
      fullRef.current = on;
      // Full screen entered from the title bar (its icon, or its row of More) keeps the focus there.
      if (on && !document.activeElement?.closest(".kb-term__bar")) termRef.current?.focus();
      // The panel's box changes with the next layout: refit the FONT. The grid follows by itself
      // once that box has settled (`useGridActions`, from `fullscreen: fs.on`), when it may be
      // taken without asking; otherwise this font refit is all that happens, as before.
      window.setTimeout(() => refitRef.current?.(), 60);
    },
  });
  // W2 — opening the panel (Open terminal, a launch, Resume) brings its bar just
  // under the app bar, once per mount; a re-render or a stream event never scrolls.
  const scrolledOnOpenRef = useRef(false);
  useEffect(() => {
    if (!panelEl || isMobile || scrolledOnOpenRef.current) return;
    scrolledOnOpenRef.current = true;
    scrollPanelIntoView(panelEl);
  }, [panelEl, isMobile]);
  // T15 — the picture layer for the CURRENT xterm instance (null before the
  // Profile builds the terminal and after teardown).
  const gfxRef = useRef<GfxHandle | null>(null);
  const [gfx, setGfx] = useState<GfxHandle | null>(null);
  const [picture, setPicture] = useState<OpenPicture | null>(null);
  const { terms } = useTerms();
  const queryClient = useQueryClient();
  const termsTimerRef = useRef<number | null>(null);
  const termRow = terms.find((t) => t.id === props.termId);
  const project = termRow?.cwd ? cwdBase(termRow.cwd) : undefined;
  // BHEAD: the typed status of the bound session, from the shared live-status
  // query (never from terminal bytes). An unbound sid ("") has no chips.
  const { rows: liveRows } = useLiveSessions();
  const liveStatus = props.sid ? liveRows.find((r) => r.session_id === props.sid)?.status : undefined;
  // FSR2: a fullscreen terminal (from the terminal list, never from bytes) leads the row with its renderer chip.
  const renderer = termRow?.renderer;
  const chips = useMemo(() => withRendererChip(statusChips(liveStatus), renderer), [liveStatus, renderer]);
  // PHUI-TERM: the phone title bar's state mark and context bar read the same beat-derived row (never bytes).
  const termLive = liveRows.find((r) => r.term === props.termId);
  // TERMLINKS: id links read the VERIFIED binding only (the live row's session_id), never props.sid
  // (which may be the server's cwd guess); the link provider is registered once, so refs carry them.
  const dispatchOn = useIdLinkDispatch();
  const idCtxRef = useRef<IdLinkCtx>({ dispatchEnabled: false, boundSid: undefined });
  idCtxRef.current = { dispatchEnabled: dispatchOn, boundSid: termLive?.session_id || undefined };
  // TERMEXPAND: the Expand control's state comes from the typed beat fields and the stream phase, never from
  // the screen's text. An activation must not trust the last RENDER (a beat can land between the render and the
  // click), so it re-reads the live row from the shared query cache and the phase from a ref the session's own
  // state callback updates: a stale enabled row never sends once a blocked beat or a detach has been seen.
  const expandIn = {
    harness: props.harness,
    phase: state.phase,
    blocked: termLive?.blocked,
    request: termLive?.request,
    mode: isMobile ? phoneMode : undefined,
  };
  const expand = expandState(expandIn);
  const expandInRef = useRef(expandIn);
  expandInRef.current = expandIn;
  const livePhaseRef = useRef<string>(state.phase);
  const sendExpand = (): boolean => {
    const row = queryClient.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.term === props.termId);
    const seen = expandInRef.current;
    const now = expandState({
      ...seen,
      phase: livePhaseRef.current,
      ...(row ? { blocked: row.blocked, request: row.request } : {}),
    });
    if (!now.offered || !now.enabled) return false;
    const ok = sessionRef.current?.sendInput(EXPAND_BYTES) ?? false;
    if (ok) lastTypedRef.current = Date.now();
    return ok;
  };
  const ctxRaw = liveStatus?.context_pct;
  const contextPct = typeof ctxRaw === "number" && Number.isFinite(ctxRaw) && ctxRaw >= 0 && ctxRaw <= 100 ? ctxRaw : null;
  // The row's owner as the list states it (null = free). It retires the hint
  // below whenever it changes.
  const listOwner: string | null | undefined = termRow ? (termRow.grid_owner ?? null) : undefined;
  // undefined = the list cannot vouch for it: no row (still loading or the read
  // failed) or a row for another grid size than the live one (a grid change the
  // list has not caught up with). UNKNOWN is not the same as free.
  const vouchedOwner: string | null | undefined = trustedOwner(termRow, grid);
  // The runner's answer to our own take/release names the owner NOW; the list
  // row is the source otherwise, and any change of the row's owner retires the
  // hint (a local attach that took the grid after us must show).
  const [ownerHint, setOwnerHint] = useState<{ owner: string | null } | null>(null);
  useEffect(() => setOwnerHint(null), [listOwner]);
  const gridOwner: string | null | undefined = ownerHint ? ownerHint.owner : vouchedOwner;
  const onOwner = useCallback((owner: string | null): void => setOwnerHint({ owner }), []);

  // BSTATE — a hint names the owner of ONE grid on ONE connection: a new grid
  // size or a connection that is no longer live retires it, and while the
  // stream is not live the chip says the size only (the owner is unknown).
  const everLiveRef = useRef(false);
  if (state.phase === "live") everLiveRef.current = true;
  const firstConnect = !everLiveRef.current;
  const ownerStale = ["reconnecting", "ended", "expired", "blocked", "sleeping"].includes(state.phase);
  const gridCols = grid?.cols;
  const gridRows = grid?.rows;
  useEffect(() => setOwnerHint(null), [gridCols, gridRows]);
  useEffect(() => {
    if (ownerStale) setOwnerHint(null);
  }, [ownerStale]);
  const chipOwner: string | null | undefined = ownerStale ? undefined : gridOwner;

  // BSTATE — the ONE polite region: a short sentence per state change.
  const [announce, setAnnounce] = useState("");
  const reconnectedRef = useRef(false);
  useEffect(() => {
    if (state.phase === "live") {
      setAnnounce(reconnectedRef.current ? "Reconnected" : "");
      reconnectedRef.current = false;
      return;
    }
    if (state.phase === "sleeping") {
      setAnnounce("");
      return;
    }
    if (overlayKind(state.phase, firstConnect) === "reconnecting" || state.phase === "expired") {
      reconnectedRef.current = true;
    }
    setAnnounce(announceText(state.phase, firstConnect, state.exitCode, state.blockedReason));
  }, [state.phase, state.exitCode, state.blockedReason, firstConnect]);

  // BSTATE — the overlay never takes focus. Only when the reader had focus ON
  // the overlay (its button) as it went away does the terminal get it back.
  const overlayFocusRef = useRef(false);
  const [screenReader, setScreenReader] = useState<boolean>(() => readScreenReader());
  const onScreenReader = useCallback((on: boolean) => {
    setScreenReader(on);
    writeScreenReader(on);
    // Live: the same Terminal, no remount, no geometry message.
    if (termRef.current) termRef.current.options.screenReaderMode = on;
  }, []);
  const overlayOn = !isMobile && overlayKind(state.phase, firstConnect) !== null;
  useEffect(() => {
    if (overlayOn || !overlayFocusRef.current) return;
    overlayFocusRef.current = false;
    const active = document.activeElement;
    if (!active || active === document.body) termRef.current?.focus();
  }, [overlayOn]);

  // Fit the live terminal into the desktop host (font only; never a take-size).
  // The fitter plans a new grid or box from scratch and verifies after the
  // renderer has painted (`fitter.ts`); only a refit of the same situation keeps
  // a font that already fits.
  const fitterRef = useRef<Fitter<Terminal, HTMLElement> | null>(null);
  // `data-kb-term-fit` on the host: "pending" from the moment a refit is armed (a resize, the font
  // gate, the fitter's own verification passes) until the last pass ran; "settled" after. Written to
  // the DOM, not React state, so a mark never re-renders the panel. The e2e reads it.
  const markFit = (v: "pending" | "settled"): void => hostRef.current?.setAttribute("data-kb-term-fit", v);
  const lastFitFontRef = useRef<number | null>(null);
  const fitDesktop = (term: Terminal, host: HTMLElement): void => {
    if (!gridRef.current) {
      markFit("settled"); // nothing to fit yet, so nothing can move
      return;
    }
    if (!fitterRef.current) {
      // The cap is never below the text size the grid is planned at: a fitted grid shows that size.
      const bounds = (): { min: number; max: number } => {
        const b = fullRef.current ? { min: FIT_MIN_FULL, max: FIT_MAX_FULL } : { min: FIT_MIN_INLINE, max: FIT_MAX_INLINE };
        return { min: b.min, max: Math.max(b.max, readTermFont()) };
      };
      fitterRef.current = createFitter<Terminal, HTMLElement>({
        run: (t, h, fresh) => {
          const g = gridRef.current;
          return g ? fitHostNow(t, h, g, { ...bounds(), fresh }) : null;
        },
        // TERMPERF: a pass that would read exactly what the last one left is not run again.
        inputs: (t, h) => {
          const g = gridRef.current;
          return g ? fitInputs(t, h, g, bounds()) : null;
        },
        key: (h) => {
          const g = gridRef.current;
          const b = bounds();
          return `${g?.cols}x${g?.rows}|${h.clientWidth}x${h.clientHeight}|${b.min}-${b.max}`;
        },
        schedule: (fn) => window.setTimeout(fn, FIT_SETTLE_MS),
        cancel: (handle) => window.clearTimeout(handle as number),
        onPending: () => markFit("pending"),
        onSettled: () => {
          // The space left around the grid, for probes and browser tests; written before the mark they wait for.
          const host = hostRef.current;
          if (host) writeFitSlack(host);
          markFit("settled");
          // TERMUI: the same numbers into the fit state, with the cell they were measured with (the
          // screen's box over the rendered grid). Read here, where the fit settles, never in render.
          const term = termRef.current;
          const slack =
            host && term
              ? settledSlack(
                  host.getAttribute("data-kb-term-slack"),
                  { width: host.clientWidth, height: host.clientHeight },
                  { cols: term.cols, rows: term.rows },
                )
              : null;
          setFit((prev) => settleFit(prev, slack));
        },
        onResult: (r) => {
          // A new font moves every cell: the picture layer re-lays out (the
          // renderer hears no event for a late font change on its own).
          if (lastFitFontRef.current !== r.fontSize) {
            lastFitFontRef.current = r.fontSize;
            gfxRef.current?.notifyMetricsChanged();
          }
          // A pass moves the font and the crop only: the settled measure stays until the next settle.
          setFit((prev) =>
            prev && prev.fontSize === r.fontSize && prev.cropped.x === r.cropped.x && prev.cropped.y === r.cropped.y
              ? prev
              : { fontSize: r.fontSize, cropped: r.cropped, settled: prev?.settled ?? null },
          );
        },
      });
    }
    fitterRef.current.refit(term, host);
  };
  // A grid change this panel did not cause (another tab, a local attach) leaves
  // the list row stale: refetch it once, after the burst of frames settles.
  const refreshTermsSoon = (): void => {
    if (termsTimerRef.current !== null) window.clearTimeout(termsTimerRef.current);
    termsTimerRef.current = window.setTimeout(() => {
      termsTimerRef.current = null;
      void queryClient.invalidateQueries({ queryKey: ["terms"] });
    }, TERMS_REFRESH_MS);
  };
  // The status sentence takes no room (a chip over the view's top-right corner), so it cannot stay:
  // it clears STATUS_CLEAR_MS after the LAST sentence, unless something else replaced it meanwhile.
  const statusTimerRef = useRef<number | null>(null);
  const say = useCallback((message: string): void => {
    setStatus(message);
    if (statusTimerRef.current !== null) window.clearTimeout(statusTimerRef.current);
    statusTimerRef.current = window.setTimeout(() => {
      statusTimerRef.current = null;
      setStatus((cur) => (cur === message ? null : cur));
    }, STATUS_CLEAR_MS);
  }, []);
  useEffect(
    () => () => {
      if (statusTimerRef.current !== null) window.clearTimeout(statusTimerRef.current);
      statusTimerRef.current = null;
      setStatus(null);
    },
    [props.termId],
  );
  // FUMINPANEL: the program's title belongs to one live connection: a reconnect or an
  // ended session must not keep showing the previous run's title.
  useEffect(() => {
    if (state.phase !== "live") setProgTitle("");
  }, [state.phase]);
  // BHEAD: `initialInput` is delivered ONCE per (terminal, text), when the
  // connection first reaches live, through the paste path and WITHOUT Enter
  // (one trailing newline is stripped). The delivered set is module-level, so a
  // reconnect, a breakpoint remount or a prop re-render never sends it again.
  const initialInput = props.initialInput;
  useEffect(() => {
    if (state.phase !== "live" || !termInst || !initialInput) return;
    const text = initialInputText(initialInput);
    if (text === "" || initialInputDelivered(props.termId, initialInput)) return;
    if (isMobileRef.current) {
      // The phone's xterm has stdin disabled: send the paste to the session directly.
      const bracketed = (termInst as { modes?: { bracketedPasteMode?: boolean } }).modes?.bracketedPasteMode === true;
      const body = text.replace(/\r?\n/g, "\r");
      if (!(sessionRef.current?.sendInput(bracketed ? `\u001b[200~${body}\u001b[201~` : body) ?? false)) return;
    } else {
      termInst.paste(text);
    }
    markInitialInputDelivered(props.termId, initialInput);
  }, [state.phase, termInst, initialInput, props.termId]);
  // FUTERMPASTE: a picture paste or drop on the desktop host uploads and pastes its path.
  const pastePath = useCallback((text: string): void => termRef.current?.paste(text), []);
  useTerminalPaste({
    hostRef,
    termId: props.termId,
    active: termInst !== null && !isMobile,
    paste: pastePath,
    say,
  });
  const measureWindow = useCallback((font?: number): WindowMeasure | null => {
    const host = hostRef.current;
    const term = termRef.current;
    if (!host || !term || !(host.clientWidth > 0)) return null;
    const r = measureCellRatio(document, term.options.fontFamily || "monospace");
    // The size the grid is planned at: the one asked for (a text-size step), else the stored one.
    const px = font ?? readTermFont();
    // The cell xterm renders at that size (measured when it is on screen, else predicted);
    // the font's own fractional cell is only the fallback.
    const cell = referenceCell(term, host, {}, px) ?? undefined;
    // The columns are planned on the width the grid may take: the host's minus the scrollbar gutter.
    return { width: gridWidth(term, host), height: host.clientHeight, font: px, cellW: r.cellW, cellH: r.cellH, cell };
  }, []);
  // The stored text size moves the fit's cap: a terminal already at the old cap grows to the new size.
  const termFontPx = useTermFont();
  useEffect(() => {
    refitRef.current?.();
  }, [termFontPx]);

  useEffect(() => {
    let dead = false;
    let transientTimer: number | null = null;

    const writeClipboardIfRecent = (data: string): void => {
      const text = osc52ClipboardText(data, lastTypedRef.current, Date.now());
      if (text !== null) void writeClipboardText(text);
    };

    // TERMURLCLICK: the link press listener and a pending deferred open, released with the terminal.
    let unbindLinks: (() => void) | null = null;
    const disposeGfx = (): void => {
      unbindLinks?.();
      unbindLinks = null;
      gfxRef.current?.dispose();
      gfxRef.current = null;
      setGfx(null);
      setPicture(null);
    };

    const createTerminal = (profile: ProfileFrame): boolean => {
      const phone = isMobileRef.current;
      // The view mounts before the Profile arrives, so its host exists.
      const host = phone ? phoneHostRef.current : hostRef.current;
      if (!host) return false;
      if (!profileMatchesBundle(profile)) {
        sessionRef.current?.block("viewer build differs from session profile");
        return false;
      }
      const term = new Terminal({
        cols: profile.cols,
        rows: profile.rows,
        scrollback: scrollbackFor(profile, phone),
        scrollOnEraseInDisplay: true,
        // ALTSCREEN1: with a program's mouse tracking on, Option-drag selects on a Mac (Shift-drag elsewhere).
        macOptionClickForcesSelection: true,
        allowProposedApi: true,
        convertEol: false,
        cursorBlink: false,
        cursorInactiveStyle: "outline",
        // Initial size only; `fitDesktop` picks the real one from the host.
        fontSize: phone
          ? readFont()
          : Math.max(
              FIT_MIN_INLINE,
              parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--fs-md")) || 14,
            ),
        fontFamily: TERM_FONT_FAMILY,
        theme: readTheme(profile.theme),
        // BANSI — nothing illegible whatever a programme paints; bold stays
        // bold (the bright slots are explicit); box/block glyphs are drawn.
        minimumContrastRatio: 4.5,
        drawBoldTextInBrightColors: false,
        customGlyphs: true,
        // BA11Y — xterm's own accessibility tree, a browser-local choice.
        screenReaderMode: readScreenReader(),
      });
      profileThemeRef.current = profile.theme;
      // The host paints the terminal's own background (no second black).
      host.style.background = term.options.theme?.background ?? "";
      attachTerm(term, host);
      // TERMUI: the terminal's input says how to leave it by keyboard (every other key is the program's).
      if (!phone) host.querySelector(".xterm-helper-textarea")?.setAttribute("aria-description", LEAVE_HINT);
      term.loadAddon(new UnicodeGraphemesAddon());
      const key = term.unicode.versions.find((k) => /grapheme/i.test(k));
      if (!key) {
        sessionRef.current?.block("width table unavailable");
        term.dispose();
        return false;
      }
      term.unicode.activeVersion = key;
      term.loadAddon(new ImageAddon({ enableSizeReports: false }));
      if (!phone) {
        try {
          const webgl = new WebglAddon();
          webgl.onContextLoss(() => webgl.dispose());
          term.loadAddon(webgl);
        } catch {
          // DOM renderer fallback.
        }
      }
      // T15: the placeholder renderer, media cache and tap-to-open layer.
      const handle = attachGfx(term, {
        compact: scrollbackFor(profile, phone) <= 20_000,
        bg: term.options.theme?.background ?? "",
        onOpenPicture: (p) => setPicture(p),
      });
      gfxRef.current = handle;
      setGfx(handle);
      // xterm's IFunctionIdentifier: prefix/intermediates are OPTIONAL
      // and validated when present (prefix 0x3c-0x3f, intermediates
      // 0x20-0x2f); every other value — including the empty string —
      // throws. Omit empty keys instead of sending them as "".
      const functionId = (prefix: string, intermediates: string, final: string): IFunctionIdentifier => {
        const id: IFunctionIdentifier = { final };
        if (prefix !== "") id.prefix = prefix;
        if (intermediates !== "") id.intermediates = intermediates;
        return id;
      };
      installReplyGuards({
        registerCsiHandler: (prefix, intermediates, final, handler) =>
          term.parser.registerCsiHandler(functionId(prefix, intermediates, final), (params) =>
            handler(flattenParams(params)),
          ),
        registerOscHandler: (code, handler) => term.parser.registerOscHandler(code, handler),
        registerDcsHandler: (prefix, intermediates, final, handler) =>
          term.parser.registerDcsHandler(functionId(prefix, intermediates, final), (data, param) =>
            handler(flattenParams(param), data),
          ),
      });
      term.parser.registerOscHandler(52, (data) => {
        if (data.includes("?")) return true;
        // Set: gated write, then swallow (return true) so xterm's
        // default OSC 52 handling never reaches the clipboard.
        writeClipboardIfRecent(data);
        return true;
      });
      // ALTSCREEN1: parser-derived alt/mouse state (module-local, never TanStack); the hint says how
      // to select once a full-screen program has taken the mouse (desktop only, once per terminal).
      altRef.current?.dispose();
      altRef.current = attachAltState(term, (s) => {
        if (s.alt && s.mouse !== "none" && !phone && !altHintedRef.current) {
          altHintedRef.current = true;
          // The header's caption slot says it, not the status sentence: that one is a chip over the
          // grid's top right corner, where the full-screen program has just started to draw.
          setTransient("Shift-drag to select (Option-drag on Mac)");
          if (transientTimer !== null) window.clearTimeout(transientTimer);
          transientTimer = window.setTimeout(() => setTransient(null), 6_000);
        }
      });
      term.attachCustomKeyEventHandler((ev) => {
        // TERMUI: F6 is the reader's key, never the program's: it moves focus out of the terminal
        // (which takes Tab, Shift+Tab and Esc for the program) to the first control of the title bar.
        if (isLeaveKey(ev)) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            leaveTerminal(host);
          }
          return false;
        }
        // xterm consults this handler for keydown, keypress AND keyup. A
        // Shift+Enter must be swallowed on all three (the keypress would
        // otherwise still emit a bare \r), but the CSI-u is sent once, on
        // the keydown.
        if (
          ev.key === "Enter" &&
          ev.shiftKey &&
          !ev.ctrlKey &&
          !ev.metaKey &&
          !ev.altKey
        ) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            if (sessionRef.current?.sendInput("\u001b[13;2u") ?? false) {
              lastTypedRef.current = Date.now();
            }
          }
          return false;
        }
        // CVVIEW: while the Conversation view covers the terminal, the scroll chords move the view.
        const move = convOpenRef.current ? readerMove(ev) : null;
        if (move !== null) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            convHandleRef.current?.move(move);
          }
          return false;
        }
        // SCROLLKEYS: Shift+Home / Shift+End go to the ends of the scroll-back, next to xterm's own
        // Shift+PageUp / Shift+PageDown. A full-screen program (ALTSCREEN1) and a terminal with no
        // scroll-back keep the keys.
        const ends = scrollKey(ev);
        if (ends !== null && !altStateOf(term).alt && term.buffer.active.baseY > 0) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            if (ends === "top") term.scrollToTop();
            else term.scrollToBottom();
          }
          return false;
        }
        // CVVIEW: a DOM selection inside the Conversation view is not xterm's
        // (`hasSelection()` is false), so Ctrl/Cmd+C would reach the agent as ^C.
        if (
          convOpenRef.current &&
          (ev.key === "c" || ev.key === "C") &&
          selectionInsideView(window.getSelection(), host.parentElement?.querySelector<HTMLElement>("[data-kb-convview]") ?? null)
        ) {
          if (convCopyAction(ev, true) === "copy") {
            ev.preventDefault();
            const picked = window.getSelection()?.toString() ?? "";
            if (picked) {
              void tryWriteClipboardText(picked).then((ok) => {
                if (!dead && !ok) toast.err("Could not copy to the clipboard");
              });
            }
            return false;
          }
        }
        // Copy only with a selection (else Ctrl/Cmd+C stays ^C); Ctrl/Cmd+Shift+C
        // always copies and +V leaves the paste to the browser's paste event.
        const action = clipboardAction(ev, term.hasSelection());
        if (action === "copy") {
          if (ev.type === "keydown") {
            ev.preventDefault();
            const sel = term.getSelection();
            if (sel) {
              // Copied: clear the selection once the write LANDED, so the next
              // Ctrl/Cmd+C has none and is ^C. A refused write keeps it and says so.
              void tryWriteClipboardText(sel).then((ok) => {
                if (dead) return;
                if (ok) term.clearSelection();
                else toast.err("Could not copy to the clipboard");
              });
            }
          }
          return false;
        }
        if (action === "paste") return false;
        return true;
      });
      // Where the button went down and whether a selection existed then: read in the capture
      // phase, before xterm's own handler clears the selection on a plain click.
      const down = { x: 0, y: 0, selection: false };
      // A plain click opens after one double-click interval, so the first click of a double-click
      // (a word selection) never leaks a tab: the second press cancels it.
      let pendingOpen: number | null = null;
      const cancelPending = (): void => {
        if (pendingOpen !== null) window.clearTimeout(pendingOpen);
        pendingOpen = null;
      };
      const onDown = (e: MouseEvent): void => {
        if (e.button !== 0) return;
        cancelPending();
        down.x = e.clientX;
        down.y = e.clientY;
        down.selection = term.hasSelection();
      };
      const downEl = term.element;
      downEl?.addEventListener("mousedown", onDown, true);
      unbindLinks = () => {
        cancelPending();
        downEl?.removeEventListener("mousedown", onDown, true);
      };
      // One activation rule for every kind of link: the TERMURLCLICK facts, then `open`.
      const activateWith = (e: MouseEvent, open: () => void): void => {
        const ok = shouldOpenLink({
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          shiftKey: e.shiftKey,
          altKey: e.altKey,
          detail: e.detail,
          selectionAtDown: down.selection,
          selectionNow: term.hasSelection(),
          movedPx: Math.hypot(e.clientX - down.x, e.clientY - down.y),
          mouse: altStateOf(term).mouse,
        });
        if (!ok) return;
        if (e.ctrlKey || e.metaKey) {
          cancelPending();
          open();
          return;
        }
        // The phone opens by tap in its own scroller (which confirms a wrapped URL);
        // a synthesized plain click must not open a second time.
        if (phone) return;
        cancelPending();
        pendingOpen = window.setTimeout(() => {
          pendingOpen = null;
          // A selection that appeared during the deferral (a drag that began on the link) wins.
          if (!dead && !term.hasSelection()) open();
        }, LINK_DEFER_MS);
      };
      const setTitle = (t: string): void => {
        if (term.element) term.element.title = t;
      };
      term.registerLinkProvider({
        provideLinks: (y, cb) => {
          const buf = term.buffer.active;
          const src = {
            length: buf.length,
            row: (i: number) => {
              const l = buf.getLine(i);
              return l ? { text: l.translateToString(true), wrapped: l.isWrapped } : null;
            },
          };
          const found = linksAtRow(src, y - 1, term.cols);
          // A URL always wins over an id token inside it (idLinksAtRow drops those matches).
          const ids = idLinksAtRow(src, y - 1, term.cols, idCtxRef.current);
          const all = [
            ...found.map((l) => ({
              range: { start: l.start, end: l.end },
              text: l.url,
              activate: (e: MouseEvent, text: string) => activateWith(e, () => openExternal(text, window)),
              // Say how a link opens (native tooltip; the phone opens a link by tap in its
              // own scroller instead). A plain click opens unless the application has the mouse.
              hover: () => setTitle(linkHint(isMacLike(navigator), altStateOf(term).mouse === "none")),
              leave: () => setTitle(""),
            })),
            ...ids.map((l) => ({
              range: { start: l.start, end: l.end },
              text: l.target.text,
              activate: (e: MouseEvent) => activateWith(e, () => openInApp(l.target.go, window)),
              hover: () => setTitle(l.target.hint),
              leave: () => setTitle(""),
            })),
          ];
          cb(all.length === 0 ? undefined : all);
        },
      });
      const syncBehind = (): void => setBehind(scrolledUp(term.buffer.active));
      term.onScroll(syncBehind);
      term.onWriteParsed(syncBehind);
      setBehind(false);
      term.onTitleChange((t) => setProgTitle(sanitizeOscTitle(t)));
      term.onBell(() => {
        const active = document.activeElement;
        const termFocused = document.hasFocus() && !!(active && term.element?.contains(active));
        if (bellNeedsAttention({ hidden: document.hidden, termFocused })) onBellRef.current?.();
      });
      term.onData((data) => {
        if (sessionRef.current?.sendInput(data) ?? false) lastTypedRef.current = Date.now();
      });
      term.onBinary((bytes) => {
        if (sessionRef.current?.sendInput(bytes) ?? false) {
          lastTypedRef.current = Date.now();
        }
      });
      // Phone: the font is the persisted step (PhoneTerminal owns it); the
      // grid is never fitted (the session grid pans instead).
      createdPhoneRef.current = phone;
      termRef.current = term;
      setTermInst(term);
      gridRef.current = { cols: profile.cols, rows: profile.rows };
      setGrid(gridRef.current);
      if (!phone) fitDesktop(term, host);
      setScrollback(scrollbackFor(profile, phone));
      setWidthActive(true);
      return true;
    };

    const sink = {
      write: (data: Uint8Array, done: () => void): void => {
        const term = termRef.current;
        if (!term) {
          done();
          return;
        }
        term.write(data, done);
      },
      reset: (): void => {
        altRef.current?.reset();
        termRef.current?.reset();
        // T15: the buffer is empty now; the picture layer follows and returns what it held.
        gfxRef.current?.onReset();
      },
      resize: (cols: number, rows: number): void => {
        const term = termRef.current;
        if (!term) return;
        if (term.cols !== cols || term.rows !== rows) term.resize(cols, rows);
        // Keep the chip, the observer's fit input and the fontSize in
        // step with the grid the size owner just set.
        gridRef.current = { cols, rows };
        setGrid(gridRef.current);
        // The list row's size/owner may now be behind: one debounced refetch.
        refreshTermsSoon();
        // Phone: the grid is never fitted (the session grid pans instead).
        const host = isMobileRef.current ? null : hostRef.current;
        if (host) fitDesktop(term, host);
      },
    };

    const session = new TermSession({
      termId: props.termId,
      sink,
      effects: {
        openSocket: (url, handlers) => {
          const ws = new WebSocket(url);
          ws.binaryType = "arraybuffer";
          ws.onmessage = (ev: MessageEvent) => {
            const data = ev.data as ArrayBuffer | string;
            if (data instanceof ArrayBuffer) handlers.onMessageBinary(new Uint8Array(data));
            else handlers.onMessageText(String(data));
          };
          ws.onclose = (ev: CloseEvent) => handlers.onClose(ev.code, ev.reason);
          ws.onerror = () => {
            // Errors surface as onclose; nothing additional to do.
          };
          return { send: (d) => ws.send(d), close: (code = 1000) => ws.close(code) };
        },
        // TERMPERF: a ticket minted when the operator pressed this terminal's switcher row is spent first.
        mintTicket: mintOrTake,
        now: () => Date.now(),
        setTimer: (fn, ms) => window.setTimeout(fn, ms),
        clearTimer: (h) => window.clearTimeout(h as number),
        random: () => Math.random(),
      },
      callbacks: {
        onState: (s) => {
          if (!dead) {
            livePhaseRef.current = s.phase;
            const prev = streamRef.current;
            streamRef.current = s;
            markOffset();
            if (!onlyOffsetMoved(prev, s)) setState(s);
            // `term.ended` refreshes the list too, but not while the event stream is down or for a terminal gone on a reconnect.
            if (s.phase === "ended" && prev.phase !== "ended") refreshTermsSoon();
          }
          if (s.phase === "live") gfxRef.current?.markLive();
        },
        onTransient: (message) => {
          if (dead) return;
          setTransient(message);
          if (transientTimer !== null) window.clearTimeout(transientTimer);
          transientTimer = window.setTimeout(() => setTransient(null), TRANSIENT_MS);
        },
        onProfile: (profile) => {
          if (dead) return;
          const existing = termRef.current;
          if (!existing) {
            createTerminal(profile);
            return;
          }
          if (
            profile.cols !== existing.cols ||
            profile.rows !== existing.rows ||
            scrollbackFor(profile, createdPhoneRef.current) !== existing.options.scrollback
          ) {
            disposeGfx();
            existing.dispose();
            termRef.current = null;
            setTermInst(null);
            if (createTerminal(profile)) sessionRef.current?.rejoinFull();
          }
        },
        onImageDef: (def: ImageDefFrame) => {
          gfxRef.current?.onImageDef(def);
        },
        onGfxReset: (gen: number) => {
          gfxRef.current?.onGfxReset(gen);
        },
        onFullJoin: () => {
          gfxRef.current?.onFullJoin();
        },
        onSizeChanged: (cols, rows, by) => {
          if (dead) return;
          setTransient(`grid ${cols}x${rows} by ${by}`);
          if (transientTimer !== null) window.clearTimeout(transientTimer);
          transientTimer = window.setTimeout(() => setTransient(null), TRANSIENT_MS);
        },
        onClipboard: (dataB64) => {
          writeClipboardIfRecent(`c;${dataB64}`);
        },
        onViewer: (v) => {
          if (!dead) setViewer(v);
        },
      },
    });
    sessionRef.current = session;
    // FUTERMFIT: the first `new Terminal` must measure the real webfont, so the
    // stream opens after the (bounded) font gate. A face that arrives after
    // the bound re-assigns the family (a changed value makes xterm re-measure)
    // and refits.
    const gate = fontGate(typeof document !== "undefined" ? document.fonts : undefined);
    void gate.ready.then((inTime) => {
      if (dead) return;
      session.start();
      if (inTime) return;
      markFit("pending");
      void gate.done.then(() => {
        const term = termRef.current;
        if (dead || !term) return;
        term.options.fontFamily = `${TERM_FONT_FAMILY}, monospace`;
        term.clearTextureAtlas();
        const host = isMobileRef.current ? null : hostRef.current;
        if (host) fitDesktop(term, host);
      });
    });

    // T17: a returning network (`online`, a bfcache `pageshow`, the tab
    // turning visible) skips a pending reconnect backoff once.
    const unbindKicks = bindNetworkKicks(window, document, () => session.kick(), (hidden) => session.setHidden(hidden));

    return () => {
      dead = true;
      unbindKicks();
      unbindLinks?.();
      unbindLinks = null;
      if (transientTimer !== null) window.clearTimeout(transientTimer);
      session.dispose();
      sessionRef.current = null;
      disposeGfx();
      const term = termRef.current;
      termRef.current = null;
      altRef.current?.dispose();
      altRef.current = null;
      term?.dispose();
      fitterRef.current?.dispose();
      fitterRef.current = null;
      if (termsTimerRef.current !== null) window.clearTimeout(termsTimerRef.current);
      termsTimerRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.termId]);

  // Desktop host wiring (click focuses, refit on resize, the e2e seam). A
  // phone view owns its own host; switching modes re-parents the SAME
  // xterm element and never touches the socket.
  useEffect(() => {
    const term = termInst;
    const host = hostRef.current;
    if (!term || isMobile || !host) return;
    attachTerm(term, host);
    (host as TermSeam).__kbTerm = term;
    const onHostClick = (): void => term.focus();
    host.addEventListener("click", onHostClick);
    // CVVIEW: while the view covers the terminal the strip's wheel belongs to the view
    // (xterm stays pinned at its bottom). The flag is read at event time.
    const onConvWheel = (e: WheelEvent): void => {
      if (!convOpenRef.current) return;
      e.stopPropagation();
      // Ctrl and the wheel is the browser's zoom, as over the view.
      if (e.ctrlKey) return;
      e.preventDefault();
      convHandleRef.current?.forwardWheel(wheelDeltaPx(e, host.clientHeight || 400));
    };
    host.addEventListener("wheel", onConvWheel, { capture: true, passive: false });
    const onFocusIn = (): void => setFocused(true);
    const onFocusOut = (): void => setFocused(false);
    host.addEventListener("focusin", onFocusIn);
    host.addEventListener("focusout", onFocusOut);
    let fitTimer: number | null = null;
    const refit = (): void => fitDesktop(term, host);
    refitRef.current = refit;
    refit();
    const observer = new ResizeObserver(() => {
      markFit("pending");
      if (fitTimer !== null) window.clearTimeout(fitTimer);
      fitTimer = window.setTimeout(refit, 100);
    });
    observer.observe(host);
    // A closed <details> hands the host zero width; opening it refits.
    const details = host.closest("details");
    details?.addEventListener("toggle", refit);
    return () => {
      observer.disconnect();
      details?.removeEventListener("toggle", refit);
      if (fitTimer !== null) window.clearTimeout(fitTimer);
      host.removeEventListener("click", onHostClick);
      host.removeEventListener("wheel", onConvWheel, true);
      host.removeEventListener("focusin", onFocusIn);
      host.removeEventListener("focusout", onFocusOut);
      setFocused(false);
      refitRef.current = null;
      (host as TermSeam).__kbTerm = undefined;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [termInst, isMobile]);

  // The tokens the theme reads are per-theme: re-read when the SPA theme changes.
  useEffect(() => {
    const term = termInst;
    if (!term) return;
    const onTheme = (): void => {
      term.options.theme = readTheme(profileThemeRef.current);
      const host = isMobileRef.current ? phoneHostRef.current : hostRef.current;
      const bg = term.options.theme.background ?? "";
      if (host) host.style.background = bg;
      gfxRef.current?.setTheme(bg);
    };
    window.addEventListener(THEME_APPLIED_EVENT, onTheme);
    return () => window.removeEventListener(THEME_APPLIED_EVENT, onTheme);
  }, [termInst]);

  const closeNow = (): void => {
    // On iOS the sheet's own history entry is popped first; the popstate then
    // re-enters here with the entry gone and closes for real.
    if (isMobileRef.current && popSheetEntry()) return;
    if (props.onClose) {
      props.onClose();
      return;
    }
    sessionRef.current?.dispose();
    sessionRef.current = null;
    gfxRef.current?.dispose();
    gfxRef.current = null;
    setGfx(null);
    setPicture(null);
    termRef.current?.dispose();
    termRef.current = null;
    setTermInst(null);
    setGrid(null);
  };
  const closePanel = (): void => {
    // A close that is waiting to send the leaving take is the close: a second press changes nothing
    // (full screen is already off by then, and closing at once would skip that take).
    if (leavingRef.current) return;
    const wasFull = fullRef.current;
    // Leave full screen first (native, key lock, overlay): the effect cleanup
    // repeats it on unmount, so a closed panel never leaves one behind.
    fs.exit();
    // A close from full screen is a leave: the page's grid is handed back before the panel goes
    // (the take is sent, not awaited). Not in full screen, or where no automatic take is allowed,
    // this closes at once.
    if (wasFull && leaveThenRef.current) {
      leavingRef.current = true;
      leaveThenRef.current(() => {
        leavingRef.current = false;
        closeNow();
      });
    } else closeNow();
  };

  // iOS Safari has no CloseWatcher: the sheet takes one history entry of its
  // own so edge-swipe Back closes it instead of leaving the page.
  const popSheetEntry = useSheetHistory(isMobile, closePanel);

  // CVVIEW: the Conversation view's wiring lives in `convview/useConvViewPanel`. The terminal's own Find
  // is for the closed state: the view has one of its own.
  const closeTermFind = useCallback((): void => setFindOpen(false), []);
  const conv = useConvViewPanel({
    termRef: termRef as unknown as RefObject<PanelTerm | null>,
    hostRef,
    paneRef,
    termInst,
    isMobile,
    harness: props.harness,
    termId: props.termId,
    liveRows,
    phase: state.phase,
    needsYou: termLive?.blocked === true,
    working: termLive?.state === "working",
    say,
    onOpened: closeTermFind,
    handleRef: convHandleRef,
    coversRef: convOpenRef,
    fitHeldRef: convFitHeldRef,
  });
  useCoveredNeeds(fs.max || conv.view?.full === true, liveRows, setAnnounce);

  // Closing Find hands the keyboard back to what opened it: the Find icon, or More when that icon is
  // folded. A bar with neither (the phone's) hands it to the terminal.
  const closeFind = (): void => {
    setFindOpen(false);
    if (!focusBack(panelEl, "kb-term-find-toggle")) termRef.current?.focus();
  };

  const runFind = (dir: 1 | -1): void => {
    const term = termRef.current;
    if (!term) return;
    const buf = term.buffer.active;
    const source = {
      length: buf.length,
      lineToString: (y: number): string => buf.getLine(y)?.translateToString(true) ?? "",
    };
    if (!findQuery) {
      setFindNote("");
      return;
    }
    const hit = findNext(source, findQuery, findHitRef.current, dir);
    if (!hit) {
      setFindNote(`0/${countHits(source, findQuery)}`);
      return;
    }
    findHitRef.current = hit;
    // A hit's line, like `select`'s row, counts from the top of the scrollback. Keep the hit on
    // screen: scroll only when it is outside the rows on show, and then to the middle.
    if (hit.line < buf.viewportY || hit.line >= buf.viewportY + term.rows) {
      const top = Math.min(Math.max(hit.line - Math.floor(term.rows / 2), 0), buf.baseY);
      term.scrollLines(top - buf.viewportY);
    }
    term.select(hit.col, hit.line, hit.length);
    setFindNote(`${countHits(source, findQuery)} matches`);
  };

  // DK-TERM-A: the desktop More menu's rows. Hooks first (this runs before the phone early return).
  const gridActs = useGridActions(
    {
    termId: props.termId,
    harness: props.harness,
    viewer,
    // Unknown stays unknown: a grid the list cannot vouch for is never treated as free.
    owner: gridOwner,
    measureWindow,
    onBeforeFit: () => {
      // Measure the box the reader can see: bring the panel up first (not in full screen).
      if (!fullRef.current) scrollPanelIntoView(panelEl, { instant: true });
    },
    say,
    onOwner,
    // Entering or leaving full screen fits the grid by itself: desktop only, and only on a live stream.
    fullscreen: fs.on,
    // A terminal launched from this window is fitted to it once, when it first goes live and is really new.
    fitOnOpen: props.fitOnOpen === true,
    live: state.phase === "live",
    startedUnix: termRow?.started_unix,
    canAutoFit: () => !isMobileRef.current && !convFitHeldRef.current && livePhaseRef.current === "live",
    // The reader's own clicks (Fit, a text-size step) need only a live stream and the desktop panel.
    phone: isMobile,
    streamGrid: () => gridRef.current,
    },
    useConfirmOptional(),
  );
  leaveThenRef.current = gridActs.leaveThen;
  // TERMUI: a grid request in flight, and the moment after it in which the stream follows with the
  // new grid: the measure of the old grid says nothing meanwhile.
  const [gridHold, setGridHold] = useState(false);
  useEffect(() => {
    if (gridActs.busy) {
      setGridHold(true);
      return;
    }
    if (!gridHold) return;
    const timer = window.setTimeout(() => setGridHold(false), GRID_FOLLOW_MS);
    return () => window.clearTimeout(timer);
  }, [gridActs.busy, gridHold]);
  // TERMUI: the grid does not match this window (somebody else chose it): the Fit icon says so.
  // From the last settled fit only, so it does not blink through the passes of a refit; never for a
  // stream that is not live or a terminal the list says has ended.
  const fitAttn = fitAttention(fit?.settled, {
    live: state.phase === "live" && termRow?.pane_dead !== true,
    busy: gridActs.busy || gridHold,
    grid,
  });
  const [guideOpen, setGuideOpen] = useState(false);
  // The Icon guide opens from its row of More, so closing it gives the focus back to More.
  const closeGuide = (): void => {
    setGuideOpen(false);
    focusBack(panelEl, null);
  };
  const openFind = (): void => {
    if (conv.open) conv.openFind();
    else setFindOpen(true);
  };
  const openCommands = (): void => {
    // The palette's state lives in the Commands button (CommandsButton owns it and its shortcut): the row asks
    // that button to open it, so there is one open path.
    panelEl?.querySelector<HTMLElement>('[data-testid="kb-term-commands-btn"]')?.click();
  };
  // TERMUI: the terminal's text size, one step at a time. The tooltip says the size it is at now.
  const font = gridActs.font;
  const fontTip = (name: string): string => `${name}, now ${font.px} px`;
  const verbIcon = (v: MoreVerb) => {
    const G = Icon[v.icon];
    return <G aria-hidden="true" />;
  };
  const row = (
    v: MoreVerb,
    extra: { onSelect: () => void; attrs?: Record<string, string>; label?: string; disabled?: boolean; reason?: string; className?: string },
  ): MenuItem => ({
    id: v.id,
    label: v.label,
    icon: verbIcon(v),
    ...(v.tone ? { tone: v.tone } : {}),
    ...extra,
  });
  const byId = (list: readonly MoreVerb[], id: string): MoreVerb => list.find((v) => v.id === id) as MoreVerb;
  const moreItems: MenuItem[] = [
    row(byId(VERBS_GROUP, "conversation"), {
      onSelect: conv.toggle,
      // FSR2: a full-screen terminal has no scroll-back for the view to read: disabled, and says why.
      ...(renderer === "fullscreen" ? { disabled: true, reason: CONV_FULLSCREEN_REASON } : {}),
      attrs: { "data-testid": "kb-term-conversation" },
    }),
    row(byId(VERBS_GROUP, "fit"), {
      onSelect: () => void gridActs.fit(),
      disabled: gridActs.busy,
      attrs: {
        "data-testid": "kb-term-more-fit",
        ...(fitAttn ? { "data-attn": "mismatch", title: mismatchSentence(fitAttn) } : {}),
      },
    }),
    ...(gridActs.canRelease
      ? [
          row(byId(VERBS_GROUP, "release"), {
            onSelect: () => void gridActs.release(),
            disabled: gridActs.busy,
            attrs: { "data-testid": "kb-term-more-release" },
          }),
        ]
      : []),
    row(byId(VERBS_GROUP, "fontDown"), {
      onSelect: () => font.step(-1),
      disabled: !font.canSmaller,
      attrs: { "data-testid": "kb-term-more-font-down", title: fontTip("Smaller text") },
    }),
    row(byId(VERBS_GROUP, "fontUp"), {
      onSelect: () => font.step(1),
      disabled: !font.canLarger,
      attrs: { "data-testid": "kb-term-more-font-up", title: fontTip("Larger text") },
    }),
    // Only while the size is not the default one.
    ...(font.isDefault ? [] : [row(FONT_RESET_VERB, { onSelect: () => font.reset(), attrs: { "data-testid": "kb-term-more-font-reset" } })]),
    // The row asks the host's Commands button to open the palette: no host actions, no button, no row.
    ...(props.headerActions
      ? [row(byId(VERBS_GROUP, "commands"), { onSelect: openCommands, attrs: { "data-testid": "kb-term-more-commands" } })]
      : []),
    row(byId(VERBS_GROUP, "find"), { onSelect: openFind, attrs: { "data-testid": "kb-term-more-find" } }),
    ...(expand.offered
      ? [
          row(byId(VERBS_GROUP, "expand"), {
            onSelect: () => void sendExpand(),
            ...(expand.enabled ? {} : { disabled: true, reason: expand.reason }),
            attrs: { "data-testid": "kb-term-more-expand", title: EXPAND_TITLE },
          }),
        ]
      : []),
    row(byId(VERBS_GROUP, "fullscreen"), {
      label: fs.on ? "Exit full screen" : "Full screen",
      onSelect: fs.toggle,
      attrs: { "data-testid": "kb-term-more-fullscreen" },
    }),
    { rule: true },
    { heading: "View" },
    row(byId(VIEW_GROUP, "screenReader"), {
      onSelect: () => onScreenReader(!screenReader),
      attrs: {
        "data-testid": "kb-term-screen-reader",
        role: "menuitemcheckbox",
        "aria-checked": String(screenReader),
      },
    }),
    {
      id: "readouts",
      label: [
        inputLabel(focused),
        grid ? chipText(grid, chipOwner) : null,
        fit ? `font ${fit.fontSize}px` : null,
        // The Cropped mark of the hidden readouts, where a desktop reader sees it.
        fit && (fit.cropped.x || fit.cropped.y) ? "cropped" : null,
      ]
        .filter((x): x is string => !!x)
        .join(" \u00b7 "),
      onSelect: () => {},
      disabled: true,
      className: "kb-term__readout",
      attrs: { "data-testid": "kb-term-more-readouts" },
    },
    row(byId(VIEW_GROUP, "guide"), { onSelect: () => setGuideOpen(true), attrs: { "data-testid": "kb-term-more-guide" } }),
    ...(props.onRequestEnd
      ? [
          { rule: true } as MenuItem,
          row(END_VERB, {
            label: endLabel(props.endRemove === true),
            onSelect: props.onRequestEnd,
            disabled: props.endPending === true,
            attrs: { "data-testid": "kb-term-end" },
          }),
        ]
      : []),
  ];
  // TERMUI: the same verbs as the title bar's icon buttons. The header places, names and folds them by
  // `moreVerbs.ts`; this is only what each does now and the state it shows. Commands is the host's own
  // button (`headerActions`); Panels, More and Close are drawn by the header and the JSX below.
  const barActs: BarAct[] = [
    {
      id: "conversation",
      onClick: conv.toggle,
      pressed: conv.open,
      ...(renderer === "fullscreen" ? { disabled: true, reason: CONV_FULLSCREEN_REASON } : {}),
    },
    {
      id: "fit",
      onClick: () => void gridActs.fit(),
      disabled: gridActs.busy,
      ...(fitAttn ? { attn: "mismatch", hint: MISMATCH_WHY[fitAttn] } : {}),
    },
    ...(gridActs.canRelease ? [{ id: "release" as const, onClick: () => void gridActs.release(), disabled: gridActs.busy }] : []),
    { id: "fontDown", onClick: () => font.step(-1), disabled: !font.canSmaller, tip: fontTip("Smaller text") },
    { id: "fontUp", onClick: () => font.step(1), disabled: !font.canLarger, tip: fontTip("Larger text") },
    {
      id: "find",
      onClick: () => {
        if (findOpen) closeFind();
        else openFind();
      },
      pressed: findOpen,
    },
    ...(expand.offered
      ? [
          {
            id: "expand" as const,
            onClick: () => void sendExpand(),
            hint: EXPAND_TITLE,
            ...(expand.enabled ? {} : { disabled: true, reason: expand.reason }),
          },
        ]
      : []),
    { id: "fullscreen", onClick: fs.toggle, pressed: fs.on },
    ...(props.onRequestEnd
      ? [{ id: "end" as const, onClick: props.onRequestEnd, label: endLabel(props.endRemove === true), disabled: props.endPending === true }]
      : []),
  ];

  const lightbox = gfx !== null ? <Lightbox picture={picture} media={gfx.media} onClose={() => setPicture(null)} /> : null;

  if (isMobile) {
    // Portaled so a collapsed ancestor <details> can never hide a modal sheet
    // (and strand its body scroll lock) when the viewport crosses the breakpoint.
    const sheet = createPortal(
      <Sheet
        open
        detent={detent}
        onDetentChange={setDetent}
        full="100dvh"
        title="Terminal"
        titleHidden
        slim
        onClose={closePanel}
        ignoreEscape={terminalOwnsEscape}
      >
        <PhoneTerminal
          harness={props.harness}
          renderer={renderer}
          switcher={props.switcher}
          binding={props.binding}
          onRequestEnd={props.onRequestEnd}
          menuItems={props.menuItems}
          expand={expand.offered ? { state: expand, send: sendExpand } : undefined}
          needsYou={termLive?.blocked === true}
          working={termLive?.state === "working"}
          contextPct={contextPct}
          project={project}
          progTitle={progTitle}
          chips={chips}
          term={termInst}
          profile={grid}
          hostRef={phoneHostRef}
          mode={phoneMode}
          onMode={setPhoneMode}
          stream={state}
          onStreamEl={bindPhoneStreamEl}
          caption={transient ?? state.caption}
          onClose={closePanel}
          onReconnect={() => sessionRef.current?.kick()}
          overlayFirstConnect={firstConnect}
          announce={announce}
          sendInput={(d) => {
            const ok = sessionRef.current?.sendInput(d) ?? false;
            if (ok) lastTypedRef.current = Date.now();
            return ok;
          }}
          renderDrive={({ measure }) => (
            <DriveDock
              grid={grid}
              termId={props.termId}
              harness={props.harness}
              viewer={viewer}
              row={termRow}
              measure={measure}
              onTyped={() => {
                lastTypedRef.current = Date.now();
              }}
              ownerHint={ownerHint}
              onOwner={onOwner}
              ownerKnown={!ownerStale}
            />
          )}
        />
      </Sheet>,
      document.body,
    );
    // Beside the sheet, not in it: the sheet answers Tab and Escape for everything it holds. In full
    // screen the browser shows only the full-screen element, so the picture goes in there.
    return (
      <>
        {sheet}
        {lightbox !== null ? createPortal(lightbox, document.fullscreenElement ?? document.body) : null}
      </>
    );
  }

  return (
    <div
      className={`kb-term${state.phase === "live" ? "" : " kb-term--idle"}${focused ? " kb-term--typing" : ""}${fs.max ? " kb-term--max" : ""}`}
      data-testid="kb-terminal"
      data-kb-term-fullscreen={fs.on ? "" : undefined}
      data-kb-reader={conv.view ? (conv.view.full ? "full" : "pane") : undefined}
      style={conv.view ? ({ "--kb-reader-h": `${conv.view.height}px` } as CSSProperties) : undefined}
      ref={setPanelEl}
      // F6 anywhere in the panel but the terminal's own input (the title bar, the Conversation
      // view's bar, the Icon guide) gives the keyboard back to the terminal (barFocus.ts).
      onKeyDown={(e) => {
        if (!isLeaveKey(e) || inTerminal(e.target as Element)) return;
        e.preventDefault();
        focusTerminal(e.currentTarget);
      }}
    >
      <TermHeader
        harness={props.harness}
        project={project}
        phase={state.phase}
        caption={transient ?? state.caption}
        blockedReason={state.blockedReason}
        progTitle={progTitle}
        chips={chips}
        actions={props.headerActions}
        compact={false}
        needsYou={termLive?.blocked === true}
        working={termLive?.state === "working"}
        fullscreen={fs.on}
        moreItems={moreItems}
        find={
          findOpen ? (
            <span className="kb-term__find" role="search">
              <Icon.Search aria-hidden="true" />
              {/* The field is the box the bar sizes (an input alone cannot be told to shrink below its built-in width). */}
              <span className="kb-term__findfield">
                <input
                  type="text"
                  className="kb-term__findinput"
                  data-testid="kb-term-find-input"
                  value={findQuery}
                  autoFocus
                  onChange={(e) => {
                    setFindQuery(e.target.value);
                    // A new query starts from the top, never from the old hit.
                    findHitRef.current = { ...FIND_START };
                    setFindNote("");
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") runFind(e.shiftKey ? -1 : 1);
                    if (e.key === "Escape") closeFind();
                  }}
                  aria-label="Find in terminal"
                />
              </span>
              <FindNote note={findNote} />
              <IconBtn
                label="Previous match"
                icon={<Icon.ArrowUp aria-hidden="true" />}
                testId="kb-term-find-prev"
                size="sm"
                className="kb-term__vbtn"
                keys="Shift Enter"
                onClick={() => runFind(-1)}
              />
              <IconBtn
                label="Next match"
                icon={<Icon.ArrowDown aria-hidden="true" />}
                testId="kb-term-find-next"
                size="sm"
                className="kb-term__vbtn"
                keys="Enter"
                onClick={() => runFind(1)}
              />
              <IconBtn
                label="Close find"
                icon={<Icon.X aria-hidden="true" />}
                testId="kb-term-find-close"
                size="sm"
                className="kb-term__vbtn"
                keys="Esc"
                onClick={closeFind}
              />
            </span>
          ) : null
        }
        readouts={
          <>
            <span
              className={`kb-term__chip kb-term__input${focused ? " kb-term__input--on" : ""}`}
              data-testid="kb-term-input"
            >
              {inputLabel(focused)}
            </span>
            {grid ? (
              <span className="kb-term__grid" data-testid="kb-term-grid">
                {chipText(grid, chipOwner)}
              </span>
            ) : null}
            {fit ? (
              <span className="kb-term__grid" data-testid="kb-term-font">
                font {fit.fontSize}px
              </span>
            ) : null}
            {fit && (fit.cropped.x || fit.cropped.y) ? (
              <span className="kb-term__hint" data-testid="kb-term-cropped" title={CROPPED_DESKTOP_HINT}>
                {CROPPED_LABEL}
              </span>
            ) : null}
          </>
        }
        bar={barActs}
      >
        <IconBtn
          label="Close"
          icon={<Icon.X aria-hidden="true" />}
          testId="kb-term-close"
          size="sm"
          className="kb-term__vbtn"
          onClick={closePanel}
        />
      </TermHeader>
      <div className="kb-term__status" role="status" aria-live="polite" data-testid="kb-term-status" title={status || undefined}>
        {status ? <span className="kb-term__status-text">{status}</span> : null}
      </div>
      {guideOpen ? (
        <div
          className="kb-term__guide"
          role="dialog"
          aria-label="Icon guide"
          data-testid="kb-term-icon-guide"
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.stopPropagation();
            closeGuide();
          }}
          onBlur={(e) => {
            // Focus went somewhere outside the guide: it closes, and the focus stays where it went.
            const to = e.relatedTarget as Node | null;
            if (to !== null && !e.currentTarget.contains(to)) setGuideOpen(false);
          }}
        >
          <div className="kb-term__guide-head">
            <span>Icon guide</span>
            <IconBtn
              label="Close guide"
              icon={<Icon.X aria-hidden="true" />}
              testId="kb-term-icon-guide-close"
              size="sm"
              autoFocus
              onClick={closeGuide}
            />
          </div>
          <ul className="kb-term__guide-list">
            {BAR_GUIDE.map((g) => {
              const G = Icon[g.icon];
              return (
                <li key={g.name} className="kb-term__guide-row">
                  <span className="kb-term__guide-ico" aria-hidden="true">
                    <G />
                  </span>
                  <span>
                    {g.name}
                    <span className="kb-term__guide-what"> {g.what}</span>
                  </span>
                </li>
              );
            })}
          </ul>
          <p className="kb-term__guide-keys" data-testid="kb-term-icon-guide-keys">
            {LEAVE_HINT}
          </p>
        </div>
      ) : null}
      <div className="kb-term__announce" role="status" aria-live="polite" data-testid="kb-term-announce">
        {announce}
      </div>
      <div
        className="kb-term__pane"
        ref={paneRef}
        role="region"
        aria-label={`${props.harness} terminal${project ? ` in ${project}` : ""}`}
        onFocus={(e) => {
          overlayFocusRef.current = !!(e.target as Element).closest?.(".kb-term-state-overlay");
        }}
        onBlur={(e) => {
          // Focus left the overlay: the terminal is not owed it back. An
          // element removed while focused (the overlay unmounting) keeps its flag.
          const to = e.relatedTarget as Element | null;
          if (!(e.target as Element).isConnected) return;
          if (!to || !to.closest?.(".kb-term-state-overlay")) overlayFocusRef.current = false;
        }}
      >
        <div
          className="kb-term__view"
          data-kb-term=""
          data-kb-term-phase={state.phase}
          data-kb-term-resets={state.resets}
          data-kb-term-gaps={state.gaps}
          data-kb-term-width={widthActive ? "unicode-graphemes" : undefined}
          data-kb-term-scrollback={scrollback > 0 ? scrollback : undefined}
          ref={bindHost}
        />
        {/* CVVIEW: BEFORE the state overlay. Both sit at --z-float, so DOM order decides. */}
        {conv.view ? (
          <ConvRunContext.Provider value={conv.run}>
            <ConvView ref={convHandleRef} {...conv.view} />
          </ConvRunContext.Provider>
        ) : null}
        <TermStateOverlay
          phase={state.phase}
          caption={state.caption}
          exitCode={state.exitCode}
          blockedReason={state.blockedReason}
          firstConnect={firstConnect}
          onReconnect={() => sessionRef.current?.kick()}
          onBack={closePanel}
          compact={false}
        />
      </div>
      {behind ? (
        <button
          type="button"
          className="kb-term__btn kb-term__jump"
          data-testid="kb-term-jump"
          onClick={() => {
            termRef.current?.scrollToBottom();
            termRef.current?.focus();
          }}
        >
          Jump to latest
        </button>
      ) : null}
      {lightbox}
    </div>
  );
}
