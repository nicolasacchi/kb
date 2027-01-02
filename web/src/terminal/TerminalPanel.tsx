// T14 — the desktop terminal panel for `/sessions/:sid`.
//
// Lazy chunk: this module and its engine (`engine.ts`) import `@xterm/*`
// and `@xterm/xterm/css/xterm.css`; they are fetched only after the user
// clicks "Open terminal" (see `TerminalPanel.lazy.ts`).
//
// The panel SHOWS an engine and owns none of it: the Terminal (built from
// the Profile frame, never constants), its connection (`session.ts`) and its
// picture layer outlive the panel in `enginePool.ts`, so a terminal that is
// left and opened again is still there. `useTermEngine.ts` takes and returns
// the engine; what is left here is the title bar, the fit, the finds and the
// Conversation view. Close disconnects; leaving in any other way does not.
//
// Reply guards (`replyGuards.ts`) ensure no terminal query is ever
// answered by the browser. FUTERMFIT: the panel fits the whole grid by font
// size (both axes, `fitHost.ts`).
// `take-size` comes from an explicit Fit click or a text-size step; from the
// reader entering or leaving full screen in this window (and closing from it);
// once from launching the terminal from this window; and, while the web owns
// the grid or nobody does, from the reader resizing the window, opening,
// closing or shrinking the side panels, opening, closing, swapping or resizing the
// pane beside this one, and once when a terminal is opened or
// switched to in this window. Focusing a terminal never takes the grid, a
// reconnect does not, and nothing that merely moves the view (a banner, the
// find bar, the status chip) does.
// (All but the two clicks run the same Fit by themselves, `GridControls.tsx`; every
// change of the box also refits the FONT, as before, capped no lower than the text
// size the grid is planned at (`termFont.ts`). "Release grid" is a click too.)
// `sizechanged` updates the chip and the caption. No `focus()` on mount
// (click focuses), no global key handler; an Escape typed in the terminal is
// always the agent's, except the one that disarms Run
// (`convview/confirmGuard.ts`).
// FUTERMFULL: full screen (`pageFullscreen.ts`: it is the page's, and this panel
// fills the pane that covers the window; entering and leaving it fit the grid to
// the new box when the grid may be taken without asking), the typing/click-to-type
// chip, Ctrl/Cmd+C copies only with a selection (else ^C), http(s) links open on
// Ctrl/Cmd-click, and Jump to latest while scrolled up.
//
// T17 — on a phone (`usePhonePanel()`) the SAME terminal, socket and
// reconnect state render through `PhoneTerminal` inside a `Sheet`. The
// engine is held here, above the mobile/desktop switch, so a rotation
// across the breakpoint re-parents the xterm element and never
// reconnects or re-seeds. A terminal created on a phone gets the DOM
// renderer only (no WebGL addon: context loss and memory pressure on
// phones, and a real phone GPU is untested), a 20,000-line scrollback
// cap and the persisted phone font; it stays that way if the viewport
// later grows (no mid-session addon load).

import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type MouseEvent, type RefObject } from "react";
import { useWheelRouting } from "./useScrollPin";
import { altStateOf } from "./altState";
import type { WheelTerm } from "./termWheel";
import { useQueryClient } from "@tanstack/react-query";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { usePhonePanel } from "../hooks/useIsMobile";
import { useSheetHistory } from "./phone/useSheetHistory";
import type { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { EngineView } from "./engine";
import { useTermEngine } from "./useTermEngine";
import { byTouch, useFocusIntent } from "./focusIntent";
import { takeFind } from "./findOffer";
import { FIT_MAX_FULL, FIT_MAX_INLINE, FIT_MIN_FULL, FIT_MIN_INLINE } from "./fit";
import { GRID_FOLLOW_MS, fitAttention, mismatchSentence, mismatchWhy, settleFit, settledSlack, type PanelFit } from "./fitMismatch";
import { fitHostNow, fitInputs, gridWidth, referenceCell, writeFitSlack } from "./fitHost";
import { createFitter, type Fitter } from "./fitter";
import { readTermFont, useTermFont } from "./termFont";
import { scrollPanelIntoView } from "./viewport";
import { measureCellRatio } from "./cellProbe";
import { useGridActions } from "./GridControls";
import { toast } from "../lib/toast";
import { useConfirmOptional } from "../components/ConfirmProvider";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import type { MenuItem } from "@kb/ui/Menu";
import type { LiveStatusRow } from "../api/sessions";
import { MoveGroupContext } from "./groups/context";
import { ModelSwitchContext } from "./model/context";
import { ATTACH_VERB, BAR_GUIDE, CLOSE_VERB, CONVERSATION_ONLY_VERB, END_VERB, FONT_RESET_VERB, FROM_EARLIER_VERB, HIDE_BAR_VERB, MODEL_VERB, MOVE_GROUP_VERB, SPLIT_GROUP, TO_EARLIER_VERB, VERBS_GROUP, VIEW_GROUP, WHOLE_FULLSCREEN_OFF, WHOLE_FULLSCREEN_VERB, coloursLabel, endLabel, type MoreVerb } from "./moreVerbs";
import { chipText, ownerClass, trustedOwner } from "./gridOwner";
import { CROPPED_DESKTOP_HINT, CROPPED_LABEL } from "./cropHint";
import type { WindowMeasure } from "./fitWindow";
import type { OpenPicture } from "./gfx";
import { Lightbox } from "./Lightbox";
import { FullscreenPortal } from "./FullscreenPortal";
import { beforeMoved, countHits, findNext, FIND_START, type FindHit } from "./find";
import { shortCountNote, useWholeHistory } from "./shortHistory";
import { FULLSCREEN_FAILED, useFullscreen, useToggleWholeOrSay } from "./useFullscreen";
import { setHideBar, useHideBar } from "./barHide";
import { useTerminalPaste } from "./useTerminalPaste";
import { AttachStatus, DropHint } from "./attach/AttachStatus";
import { tellPrompt } from "./attach/attach";
import { tellQuotePlace } from "./quote/quotePlace";
import { TermQuote } from "./quote/TermQuote";
import { cursorRowHasText, cursorTouchesText } from "./attach/promptRef";
import { inputLabel } from "./input";
import type { IdLinkCtx } from "./idLinks";
import { useIdLinkDispatch } from "./useIdLinkGate";
import { setOpenAs, useOpenAs } from "./openAs";
import { coloursItem, useTerminalLook } from "./useTerminalLook";
import { chooseKind } from "./liveLook";
import { KeepsColours } from "./KeepsColours";
import { SwitchedWay } from "./SwitchedWay";
import { GoOnHere } from "./restart/GoOnHere";
import { WaysMenuContext } from "./ways/context";
import { WayStartLine } from "./ways/WayStartLine";
import { useTerms } from "./useTerms";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../hooks/useLiveSessions";
import { cwdBase } from "../components/TermControls";
import { statusChips, withRendererChip } from "./statusChips";
import { withLimitChip } from "./limits/limitsModel";
import { useLimitChip } from "./limits/useUsageLimits";
import { NO_AGENT_KEYS } from "./agentKeys";
import { agentKeysNow, agentOnAltScreen, CONV_FULLSCREEN_REASON, CONV_NONE_REASON, extraKeys, hasNoConversation, findScreenNote, type ExtraKey } from "./harnessCaps";
import { EXPAND_BYTES, EXPAND_TITLE, expandState, extraKeyState } from "./expandKey";
import { TermHeader, type BarAct } from "./TermHeader";
import { FindNote } from "./FindNote";
import { LEAVE_HINT, focusBack, focusTerminal, inTerminal, isLeaveKey, leaveAgentLarge, phonePanelFocus } from "./barFocus";
import { HeldText } from "./HeldText";
import { WaitingText } from "./WaitingText";
import { TermStateOverlay, announceText, overlayKind } from "./TermStateOverlay";
import { initialInputDelivered, initialInputText, markInitialInputDelivered } from "./initialInput";
import type { TerminalPanelProps } from "./TerminalPanel.lazy";
import { PhoneTerminal, attachTerm, type PhoneMode } from "./phone/PhoneTerminal";
import { DriveDock } from "./phone/DriveDock";
import { WhenDoneBar } from "./prompts/WhenDoneBar";
import { terminalOwnsEscape } from "./phone/escape";
import { readScreenReader, writeScreenReader } from "./screenReaderPref";
import { createPortal } from "react-dom";
import { ConvRunContext } from "./convview/ConvRun";
import { ConvView, type ConvViewHandle } from "./convview/ConvView";
import { selectionInsideView } from "./convview/convCopy";
import { wheelDeltaPx } from "./convview/convState";
import { useConvViewPanel, type PanelTerm } from "./convview/useConvViewPanel";
import { useCoveredNeeds } from "./needs/useCoveredNeeds";
import { useLooking } from "./looked";
import { AgentLarge } from "./agents/AgentLarge";
import { useLargeAgent } from "./agents/agentLarge";
import { useTermRail } from "./rail/context";
import { useIsOnlyPane } from "./split/paneContext";
import { staysOpen } from "./split/splitPage";
import "./terminal.css";

/** The status sentence (an overlay chip, never a row) clears itself this long after the last one. */
const STATUS_CLEAR_MS = 8_000;
/** One `["terms"]` refetch this long after the last grid-change frame (W1). */
const TERMS_REFRESH_MS = 300;
/** Verification passes run this long after a fit, once the renderer has painted. */
const FIT_SETTLE_MS = 60;

/** e2e seam: `container.__kbTerm` exposes the live instance (no window global). */
type TermSeam = HTMLElement & { __kbTerm?: Terminal };

const OFFSET_ATTR = "data-kb-term-offset";
function setOffsetAttr(el: HTMLElement | null, value: string): void {
  if (el && el.getAttribute(OFFSET_ATTR) !== value) el.setAttribute(OFFSET_ATTR, value);
}

export function TerminalPanel(props: TerminalPanelProps) {
  // One of two terminals on a page is a desktop panel, until the page leaves it alone there.
  const phonePanel = usePhonePanel();
  const isMobile = useIsOnlyPane() && phonePanel;
  const isMobileRef = useRef(isMobile);
  isMobileRef.current = isMobile;
  const [detent, setDetent] = useState<Detent>("full");
  const [phoneMode, setPhoneMode] = useState<PhoneMode>("watch");
  const hostRef = useRef<HTMLDivElement | null>(null);
  const phoneHostRef = useRef<HTMLDivElement | null>(null);
  const phoneStreamElRef = useRef<HTMLElement | null>(null);
  const paneRef = useRef<HTMLDivElement | null>(null);
  // CVVIEW: whether the Conversation view covers the terminal lives in a ref too, because the
  // terminal's own handlers (keys, data, wheel) are created once per Terminal.
  const convOpenRef = useRef(false);
  const convHandleRef = useRef<ConvViewHandle | null>(null);
  /** The terminal's box is not its own (the view is full screen, or collapsed): the automatic fit waits. */
  const convFitHeldRef = useRef(false);
  const onBellRef = useRef(props.onBell);
  onBellRef.current = props.onBell;
  const [picture, setPicture] = useState<OpenPicture | null>(null);
  /** Where the Conversation view ends (px of the window), or null. */
  const readerBottom = useCallback(
    (): number | null => paneRef.current?.querySelector<HTMLElement>("[data-kb-convview]")?.getBoundingClientRect().bottom ?? null,
    [],
  );
  // What the engine needs of a mounted panel. Made once, in the first render: everything it calls
  // reads refs or sets state.
  const [view] = useState<EngineView>(() => ({
    host: () => (isMobileRef.current ? phoneHostRef.current : hostRef.current),
    refit: () => refitDesktop(),
    refitPending: () => markFit("pending"),
    offset: (applied) => {
      setOffsetAttr(hostRef.current, String(applied));
      setOffsetAttr(phoneStreamElRef.current, String(applied));
    },
    refreshTerms: () => refreshTermsSoon(),
    openPicture: setPicture,
    bell: () => onBellRef.current?.(),
    idLinks: () => idCtxRef.current,
    agentKeys: (alt) => agentKeysRef.current(alt),
    covered: () => convOpenRef.current,
    moveReader: (move) => convHandleRef.current?.move(move),
    coveredTo: readerBottom,
    pickedInReader: () =>
      selectionInsideView(window.getSelection(), paneRef.current?.querySelector<HTMLElement>("[data-kb-convview]") ?? null),
  }));
  const { engineRef, termRef, facts, closeOnLeave, close } = useTermEngine(props.termId, isMobile ? "phone" : "desktop", view);
  const { state, term: termInst, grid, scrollback, widthActive, gfx, progTitle, viewer, behind, history, transient } = facts;
  // The operator looks at the terminal's screen: a live one, or the last one of a program that has ended. On the
  // phone the sheet must be up and the screen, not its text (Read mode), on it.
  const rail = useTermRail();
  const screenShows = (state.phase === "live" || state.phase === "ended") && (!isMobile || (detent === "full" && phoneMode === "watch"));
  const agentLarge = useLargeAgent(props.termId) !== null;
  useLooking(props.termId, rail.presumed ? undefined : rail.sid, screenShows && !behind && !agentLarge);
  // A terminal that is shown again is usually back within a moment: until that has passed, what the
  // reader sees (the state card, the title bar's mark, the dimmed text) does not speak of it.
  const quiet = facts.quiet && (state.phase === "connecting" || state.phase === "reconnecting" || state.phase === "sleeping");
  const shownPhase = quiet ? "live" : state.phase;
  const shownCaption = quiet ? "live" : state.caption;
  // TERMPERF: the stream reports a state with every data frame, and all that moved then is the offset.
  // It is never rendered: it is written on the element that carries it (the desktop host, the phone
  // view's viewport), like `markFit`, when the element mounts and with every message after.
  const bindHost = useCallback(
    (el: HTMLDivElement | null): void => {
      hostRef.current = el;
      setOffsetAttr(el, String(engineRef.current?.applied ?? 0));
    },
    [engineRef],
  );
  const bindPhoneStreamEl = useCallback(
    (el: HTMLElement | null): void => {
      phoneStreamElRef.current = el;
      setOffsetAttr(el, String(engineRef.current?.applied ?? 0));
    },
    [engineRef],
  );
  // FUTERMFIT — the last fit (font and crop, for the chip and the hint; and what the last SETTLED
  // fit left around the grid, for the Fit icon's mismatch mark), and the in-panel status line.
  const [fit, setFit] = useState<PanelFit | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  /** The last search: how many matches, whether it stands on one, and whether the history counts (not on the alternate screen). */
  const [found, setFound] = useState<{ total: number; hit: boolean; inHistory: boolean } | null>(null);
  const findHitRef = useRef<FindHit>({ ...FIND_START });
  // A hit of the search over all terminals opened this one: its Find starts with the text found. The
  // phone's Find is another one (`PhoneFindBar`), and there the terminal only opens.
  /** The terminal had the keyboard when Find was opened: closing Find gives it back there. */
  const findFromTerm = useRef(false);
  useEffect(() => {
    const text = takeFind(props.termId);
    if (text === null || isMobile) return;
    findHitRef.current = { ...FIND_START };
    findFromTerm.current = false;
    setFindQuery(text);
    setFindOpen(true);
  }, [props.termId, isMobile]);
  const findDirRef = useRef<1 | -1>(1);
  // FUTERMFULL — the panel element (state: it may have to be its own cover, `useFullscreen.ts`),
  // whether the terminal has focus, whether the view is scrolled up, and the
  // refit the full-screen change asks for.
  const [panelEl, setPanelEl] = useState<HTMLDivElement | null>(null);
  // SCROLLPIN: a wheel over the panel's chrome scrolls the terminal (xterm owns its own element).
  // ALTSCREEN1: the adapter adds what a full-screen program needs (its mouse state, a way to send reports).
  const getWheelTerm = useCallback((): WheelTerm | null => {
    const t = termRef.current;
    if (!t) return null;
    return {
      rows: t.rows,
      cols: t.cols,
      element: t.element,
      scrollLines: (n) => t.scrollLines(n),
      altState: () => altStateOf(t),
      sendInput: (d) => engineRef.current?.sendInput(d) ?? false,
    };
  }, [engineRef, termRef]);
  useWheelRouting(panelEl, getWheelTerm);
  const [focused, setFocused] = useState(false);
  const fullRef = useRef(false);
  const refitRef = useRef<(() => void) | null>(null);
  // `useGridActions().leaveThen`, for `closePanel` (declared before the hook runs), and whether a
  // close is waiting on it.
  const leaveThenRef = useRef<((done: () => void) => void) | null>(null);
  const leavingRef = useRef(false);
  /** The phone's Hide was pressed. Without CloseWatcher the panel then goes away by a Back of its own, which is still the button's. */
  const hideRef = useRef(false);
  const fs = useFullscreen(panelEl, isMobile);
  const fsOn = fs.on && !isMobile;
  const hideBar = useHideBar();
  // Read by the fit from the first one on: a panel that is mounted in full screen starts with its bounds.
  fullRef.current = fsOn;
  // The panel's box changes with the next layout: refit the FONT. The grid follows by itself
  // once that box has settled (`useGridActions`, from `fullscreen`), when it may be
  // taken without asking; otherwise this font refit is all that happens, as before.
  const fsWas = useRef(fsOn);
  useEffect(() => {
    if (fsWas.current === fsOn) return;
    fsWas.current = fsOn;
    const timer = window.setTimeout(() => refitRef.current?.(), 60);
    return () => window.clearTimeout(timer);
  }, [fsOn]);
  // Entering gives the keyboard to the terminal. Entered from the title bar (its icon, or its row of More), or
  // while the conversation is read, it stays there; and a terminal that comes on screen in full screen is
  // the business of what brought it (`focusIntent.ts`).
  const pageOnWas = useRef(fs.pageOn);
  useEffect(() => {
    const was = pageOnWas.current;
    pageOnWas.current = fs.pageOn;
    if (was || !fsOn) return;
    if (!document.activeElement?.closest(".kb-term__bar, .kb-convview, .kb-agentlarge")) termRef.current?.focus();
  }, [fs.pageOn, fsOn, termRef]);
  // W2 — opening the panel (Open terminal, a launch, Resume) brings its bar just
  // under the app bar, once per mount; a re-render or a stream event never scrolls. In full screen there is no
  // page to scroll.
  const scrolledOnOpenRef = useRef(false);
  useEffect(() => {
    if (!panelEl || isMobile || scrolledOnOpenRef.current) return;
    scrolledOnOpenRef.current = true;
    if (!fullRef.current) scrollPanelIntoView(panelEl);
  }, [panelEl, isMobile]);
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
  const limit = useLimitChip(props.harness, liveStatus?.provider);
  const chips = useMemo(
    () => withLimitChip(withRendererChip(statusChips(liveStatus), renderer, props.harness), limit),
    [liveStatus, renderer, props.harness, limit],
  );
  const agentOnAlt = agentOnAltScreen(props.harness, renderer);
  // PHUI-TERM: the phone title bar's state mark and context bar read the same beat-derived row (never bytes).
  const termLive = liveRows.find((r) => r.term === props.termId);
  // TERMLINKS: id links read the VERIFIED binding only (the live row's session_id), never props.sid
  // (which may be the server's cwd guess); the engine asks for them when a row is looked at.
  const dispatchOn = useIdLinkDispatch();
  const idCtxRef = useRef<IdLinkCtx>({ dispatchEnabled: false, boundSid: undefined });
  idCtxRef.current = { dispatchEnabled: dispatchOn, boundSid: termLive?.session_id || undefined };
  // The agent's own chords (`agentKeys.ts`): the engine asks at each key.
  const agentKeysRef = useRef<EngineView["agentKeys"]>(() => NO_AGENT_KEYS);
  agentKeysRef.current = (alt) => agentKeysNow(props.harness, renderer, alt);
  // TERMEXPAND: the Expand control's state comes from the typed beat fields and the stream phase, never from
  // the screen's text. An activation must not trust the last RENDER (a beat can land between the render and the
  // click), so it re-reads the live row from the shared query cache and the phase from the engine, which is
  // ahead of it: a stale enabled row never sends once a blocked beat or a detach has been seen.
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
  const sendExpand = (): boolean => {
    const row = queryClient.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.term === props.termId);
    const seen = expandInRef.current;
    const now = expandState({
      ...seen,
      phase: engineRef.current?.phase ?? seen.phase,
      ...(row ? { blocked: row.blocked, request: row.request } : {}),
    });
    if (!now.offered || !now.enabled) return false;
    return engineRef.current?.sendInput(EXPAND_BYTES) ?? false;
  };
  // The agent's other keys with a row in More go the same way. A program that lies over the agent would take them.
  const ownKeys = extraKeys(props.harness);
  const ownKeyState = extraKeyState(expandIn);
  const sendOwnKey = (key: ExtraKey): boolean => {
    const phase = engineRef.current?.phase ?? expandInRef.current.phase;
    if (!extraKeyState({ ...expandInRef.current, phase }).enabled) return false;
    if (altStateOf(termRef.current).alt && !agentOnAlt) {
      toast.info("Not sent: another program is on the screen.");
      return false;
    }
    return engineRef.current?.sendInput(key.bytes) ?? false;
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
  const firstConnect = !facts.everLive;
  const ownerStale = ["reconnecting", "ended", "expired", "blocked", "sleeping"].includes(state.phase);
  const gridCols = grid?.cols;
  const gridRows = grid?.rows;
  useEffect(() => setOwnerHint(null), [gridCols, gridRows]);
  useEffect(() => {
    if (ownerStale) setOwnerHint(null);
  }, [ownerStale]);
  const chipOwner: string | null | undefined = ownerStale ? undefined : gridOwner;
  const sizedElsewhere = ownerClass(chipOwner) === "elsewhere";

  // BSTATE — the ONE polite region: a short sentence per state change.
  const [announce, setAnnounce] = useState("");
  const reconnectedRef = useRef(false);
  useEffect(() => {
    if (shownPhase === "live") {
      setAnnounce(reconnectedRef.current ? "Reconnected" : "");
      reconnectedRef.current = false;
      return;
    }
    if (shownPhase === "sleeping") {
      setAnnounce("");
      return;
    }
    if (overlayKind(shownPhase, firstConnect) === "reconnecting" || shownPhase === "expired") {
      reconnectedRef.current = true;
    }
    setAnnounce(announceText(shownPhase, firstConnect, state.exitCode, state.blockedReason));
  }, [shownPhase, state.exitCode, state.blockedReason, firstConnect]);

  // BSTATE — the overlay never takes focus. Only when the reader had focus ON
  // the overlay (its button) as it went away does the terminal get it back.
  const overlayFocusRef = useRef(false);
  const [screenReader, setScreenReader] = useState<boolean>(() => readScreenReader());
  const onScreenReader = useCallback((on: boolean) => {
    setScreenReader(on);
    writeScreenReader(on);
    // Live: the same Terminal, no remount, no geometry message.
    if (termRef.current) termRef.current.options.screenReaderMode = on;
  }, [termRef]);
  const overlayOn = !isMobile && overlayKind(shownPhase, firstConnect) !== null;
  useEffect(() => {
    if (overlayOn || !overlayFocusRef.current) return;
    overlayFocusRef.current = false;
    const active = document.activeElement;
    if (!active || active === document.body) termRef.current?.focus();
  }, [overlayOn, termRef]);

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
    if (!engineRef.current?.size) {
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
          const g = engineRef.current?.size;
          return g ? fitHostNow(t, h, g, { ...bounds(), fresh }) : null;
        },
        // TERMPERF: a pass that would read exactly what the last one left is not run again.
        inputs: (t, h) => {
          const g = engineRef.current?.size;
          return g ? fitInputs(t, h, g, bounds()) : null;
        },
        key: (h) => {
          const g = engineRef.current?.size;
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
            engineRef.current?.gfx?.notifyMetricsChanged();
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
  /** Phone: the grid is never fitted (the session grid pans instead). */
  const refitDesktop = (): void => {
    const term = termRef.current;
    const host = hostRef.current;
    if (term && host && !isMobileRef.current) fitDesktop(term, host);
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
  // None of these outlives the terminal it was for: the next one may be in the box right after.
  useLayoutEffect(
    () => () => {
      fitterRef.current?.dispose();
      fitterRef.current = null;
      if (termsTimerRef.current !== null) window.clearTimeout(termsTimerRef.current);
      termsTimerRef.current = null;
      setPicture(null);
    },
    [props.termId],
  );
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
      if (!(engineRef.current?.sendInput(bracketed ? `\u001b[200~${body}\u001b[201~` : body) ?? false)) return;
    } else {
      termInst.paste(text);
    }
    markInitialInputDelivered(props.termId, initialInput);
  }, [state.phase, termInst, initialInput, props.termId, engineRef]);
  // ATTACH: files that are pasted, dropped or chosen are uploaded and written on the prompt.
  const files = useTerminalPaste({
    hostRef,
    dropEl: panelEl,
    termId: props.termId,
    harness: props.harness,
    viewer,
    qc: queryClient,
    active: termInst !== null && !isMobile,
    say,
    focus: () => termRef.current?.focus(),
  });
  // Whoever writes a file on the prompt asks whether text stands right before the cursor.
  useEffect(() => tellPrompt(props.termId, () => cursorTouchesText(termRef.current)), [props.termId, termRef]);
  // The same for a quote, which begins on a new line behind any text, and needs the paste rules of the program.
  const viewerRef = useRef(viewer);
  viewerRef.current = viewer;
  useEffect(
    () =>
      tellQuotePlace(props.termId, {
        rowHasText: () => cursorRowHasText(termRef.current),
        touches: () => cursorTouchesText(termRef.current),
        brackets: () => (termRef.current as { modes?: { bracketedPasteMode?: boolean } } | null)?.modes?.bracketedPasteMode ?? null,
        viewer: () => viewerRef.current,
        // The phone types elsewhere (`PhoneTerminal`).
        ...(isMobile ? {} : { focus: () => termRef.current?.focus() }),
      }),
    [props.termId, termRef, isMobile],
  );
  /** "Upload files" of More. Here and not in the menu, which is gone when the files are chosen. */
  const fileRef = useRef<HTMLInputElement | null>(null);
  /** The phone's dock takes a file pasted into the grid's own input: its caption line says what became of it. */
  const dockAttachRef = useRef<((files: File[]) => void) | null>(null);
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
  }, [termRef]);
  // The stored text size moves the fit's cap: a terminal already at the old cap grows to the new size.
  const termFontPx = useTermFont();
  useEffect(() => {
    refitRef.current?.();
  }, [termFontPx]);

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
  // The keyboard goes into the terminal the operator has just opened, once its stream is live. Never on
  // the phone layout, and never into a program that has ended (its last screen is a live stream for a moment).
  // After the wiring above: that is what hears that the terminal has the focus.
  useFocusIntent(
    props.termId,
    !isMobile && termInst !== null && state.phase === "live" && termRow?.pane_dead !== true,
    () => termRef.current?.focus(),
  );

  const leaveNow = (byFinger: boolean): void => {
    // On iOS the sheet's own history entry is popped first; the popstate then
    // re-enters here with the entry gone and closes for real.
    if (isMobileRef.current && popSheetEntry()) return;
    // Without a host to unmount this panel, the connection goes and the panel stays, empty.
    if (props.onClose) props.onClose(byFinger, isMobileRef.current && !hideRef.current);
    else close();
  };
  /** The panel goes away; its terminal stays open for the next look (the phone's Hide, Back, a swipe). */
  const leave = (byFinger: boolean): void => {
    // A close that is waiting to send the leaving take is the close: a second press changes nothing
    // (full screen is already off by then, and closing at once would skip that take).
    if (leavingRef.current) return;
    // The other terminal of the page stays, and full screen with it: it covers the window next.
    const stays = !isMobileRef.current && staysOpen(props.termId) !== null;
    const wasFull = fullRef.current && !stays;
    if (wasFull) fs.exit();
    // A close from full screen is a leave: the page's grid is handed back before the panel goes
    // (the take is sent, not awaited). Not in full screen, or where no automatic take is allowed,
    // this closes at once.
    if (wasFull && leaveThenRef.current) {
      leavingRef.current = true;
      leaveThenRef.current(() => {
        leavingRef.current = false;
        leaveNow(byFinger);
      });
    } else leaveNow(byFinger);
  };
  const leavePanel = (): void => leave(false);
  const hidePanel = (): void => {
    hideRef.current = true;
    leavePanel();
  };
  /** Close: the panel goes away and the terminal is disconnected (the program runs on). */
  const closeNow = (byFinger: boolean): void => {
    closeOnLeave();
    leave(byFinger);
  };
  const closePanel = (e: MouseEvent): void => closeNow(byTouch(e));

  // iOS Safari has no CloseWatcher: the sheet takes one history entry of its
  // own so edge-swipe Back closes it instead of leaving the page.
  const popSheetEntry = useSheetHistory(isMobile, leavePanel);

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
    agentOnAlt,
    termId: props.termId,
    liveRows,
    phase: shownPhase,
    needsYou: termLive?.blocked === true,
    working: termLive?.state === "working",
    say,
    onOpened: closeTermFind,
    handleRef: convHandleRef,
    coversRef: convOpenRef,
    fitHeldRef: convFitHeldRef,
    page: { on: fsOn, toggle: fs.toggle, keys: fs.keys },
  });
  useCoveredNeeds(fsOn || conv.view?.full === true, liveRows, setAnnounce);
  // The conversation alone, in the terminal's place.
  const alone = props.conversation;
  const showAlone = (): void => alone?.show();
  const toggleConversation = alone?.first === true ? showAlone : conv.toggle;
  // The Conversation view is off where the program has none (a shell), and (FSR2) on a full screen whose
  // prompt is not at the bottom for the view to leave visible. An agent with no session linked yet keeps it: the
  // link can still arrive, and a press says why there is nothing to read. So does any program with a session: its
  // capture can be read whatever the table says of it (codex, opencode), and an open reader closes by its icon.
  const convOff: { disabled?: boolean; reason?: string } =
    hasNoConversation(props.harness) && !props.sid && !conv.open
      ? { disabled: true, reason: CONV_NONE_REASON }
      : renderer === "fullscreen" && !agentOnAlt
        ? { disabled: true, reason: CONV_FULLSCREEN_REASON }
        : {};
  // Said before the press: here the Conversation takes the terminal's place instead of lying over it.
  const inPlace = alone?.first === true && convOff.disabled !== true ? "In place of the terminal" : undefined;
  const openAs = useOpenAs();
  const look = useTerminalLook(props.termId);

  /** The keyboard is in this panel's terminal. */
  const keyboardInTerm = (): boolean => {
    const at = document.activeElement;
    return inTerminal(at) && panelEl?.contains(at) === true;
  };
  // Closing Find hands the keyboard back to the terminal when it had it at the open (a mouse press on the icon
  // or on More leaves it there), else to what opened it: the Find icon, or More when that icon is
  // folded. A bar with neither (the phone's) hands it to the terminal.
  const closeFind = (): void => {
    // Also when the reader has gone back to the terminal since, and closes Find with the mouse.
    const toTerm = findFromTerm.current || keyboardInTerm();
    setFindOpen(false);
    if (toTerm || !focusBack(panelEl, "kb-term-find-toggle")) termRef.current?.focus();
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
      setFound(null);
      return;
    }
    findDirRef.current = dir;
    // Find may have been opened over a full-screen program, whose screen is all there is to search.
    const inHistory = buf.type !== "alternate";
    if (inHistory && history === "short") engineRef.current?.loadHistory();
    const hit = findNext(source, findQuery, findHitRef.current, dir);
    setFound({ total: countHits(source, findQuery), hit: hit !== null, inHistory });
    if (!hit) return;
    findHitRef.current = hit;
    // A hit's line, like `select`'s row, counts from the top of the scrollback. Keep the hit on
    // screen: scroll only when it is outside the rows on show, and then to the middle.
    if (hit.line < buf.viewportY || hit.line >= buf.viewportY + term.rows) {
      const top = Math.min(Math.max(hit.line - Math.floor(term.rows / 2), 0), buf.baseY);
      term.scrollLines(top - buf.viewportY);
    }
    term.select(hit.col, hit.line, hit.length);
  };
  // Find in a terminal that was opened with its newest lines only: the older ones are fetched as soon
  // as it is open, and the search is made again when they are there. It stays on the match it stood
  // on; with none before, it finds the first one of all.
  useWholeHistory(history, findOpen, {
    need: () => {
      if (termRef.current?.buffer.active.type !== "alternate") engineRef.current?.loadHistory();
    },
    rows: () => termRef.current?.buffer.active.length ?? 0,
    arrived: (added) => {
      if (found === null || !found.inHistory) return;
      if (!found.hit) return runFind(findDirRef.current);
      findHitRef.current = beforeMoved(findHitRef.current, added);
      runFind(1);
    },
  });
  // FSR2: a full-screen agent scrolls its own history, so Find has the screen alone: say so as it opens.
  useEffect(() => {
    if (findOpen && renderer === "fullscreen" && termRef.current?.buffer.active.type === "alternate") say(findScreenNote(props.harness));
  }, [findOpen, renderer, props.harness, say, termRef]);
  const findNote =
    found === null ? ""
    : found.inHistory && history !== "whole" ? shortCountNote(found.total, history)
    : found.hit ? `${found.total} matches`
    : `0/${found.total}`;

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
    fullscreen: !isMobile && fs.settled,
    barHidden: hideBar,
    covered: !isMobile && fs.covered,
    // A terminal launched from this window is fitted to it once, when it first goes live and is really new.
    fitOnOpen: props.fitOnOpen === true,
    live: state.phase === "live",
    startedUnix: termRow?.started_unix ?? undefined,
    canAutoFit: () => !isMobileRef.current && !convFitHeldRef.current && engineRef.current?.phase === "live",
    // The reader's own clicks (Fit, a text-size step) need only a live stream and the desktop panel.
    phone: isMobile,
    streamGrid: () => engineRef.current?.size ?? null,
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
    if (conv.open) {
      conv.openFind();
      return;
    }
    // Asked for again while it is open, from its own field: where it was opened from still counts.
    findFromTerm.current = keyboardInTerm() || (findOpen && findFromTerm.current);
    setFindOpen(true);
  };
  const openCommands = (): void => {
    // The palette's state lives in the Commands button (CommandsButton owns it and its shortcut): the row asks
    // that button to open it, so there is one open path.
    panelEl?.querySelector<HTMLElement>('[data-testid="kb-term-commands-btn"]')?.click();
  };
  // TERMUI: the terminal's text size, one step at a time. The tooltip says the size it is at now.
  const font = gridActs.font;
  // With the reader open it has its own two sizes, so these say which text they change.
  const fontTip = (way: "Smaller" | "Larger"): string => `${way} ${conv.open ? "terminal text" : "text"}, now ${font.px} px`;
  const verbIcon = (v: MoreVerb) => {
    const G = Icon[v.icon];
    return <G aria-hidden="true" />;
  };
  const toggleWhole = useToggleWholeOrSay(fs, () => say(FULLSCREEN_FAILED));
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
  const changeModel = useContext(ModelSwitchContext);
  const moveGroup = useContext(MoveGroupContext);
  const waysMenu = useContext(WaysMenuContext);
  const moreItems: MenuItem[] = [
    row(byId(VERBS_GROUP, "conversation"), {
      onSelect: toggleConversation,
      ...convOff,
      attrs: { "data-testid": "kb-term-conversation", ...(inPlace ? { title: inPlace } : {}) },
    }),
    // Where the icon goes there already it is the same row twice.
    ...(alone && !alone.first ? [row(CONVERSATION_ONLY_VERB, { onSelect: showAlone, attrs: { "data-testid": "kb-term-conversation-only" } })] : []),
    row(byId(VERBS_GROUP, "fit"), {
      onSelect: () => void gridActs.fit(),
      disabled: gridActs.busy,
      attrs: {
        "data-testid": "kb-term-more-fit",
        ...(fitAttn ? { "data-attn": "mismatch", title: mismatchSentence(fitAttn, sizedElsewhere) } : {}),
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
      attrs: { "data-testid": "kb-term-more-font-down", title: fontTip("Smaller") },
    }),
    row(byId(VERBS_GROUP, "fontUp"), {
      onSelect: () => font.step(1),
      disabled: !font.canLarger,
      attrs: { "data-testid": "kb-term-more-font-up", title: fontTip("Larger") },
    }),
    // Only while the size is not the default one.
    ...(font.isDefault ? [] : [row(FONT_RESET_VERB, { onSelect: () => font.reset(), attrs: { "data-testid": "kb-term-more-font-reset" } })]),
    // The row asks the host's Commands button to open the palette: no host actions, no button, no row.
    ...(props.headerActions
      ? [row(byId(VERBS_GROUP, "commands"), { onSelect: openCommands, attrs: { "data-testid": "kb-term-more-commands" } })]
      : []),
    ...(changeModel ? [row(MODEL_VERB, { onSelect: changeModel, attrs: { "data-testid": "kb-term-more-model" } })] : []),
    row(byId(VERBS_GROUP, "find"), { onSelect: openFind, attrs: { "data-testid": "kb-term-more-find" } }),
    row(ATTACH_VERB, { onSelect: () => fileRef.current?.click(), attrs: { "data-testid": "kb-term-more-attach" } }),
    ...(waysMenu ? [row(FROM_EARLIER_VERB, { onSelect: waysMenu.openList, attrs: { "data-testid": "kb-term-more-from-earlier" } })] : []),
    ...(waysMenu?.toEarlier ? [row(TO_EARLIER_VERB, { onSelect: waysMenu.toEarlier, attrs: { "data-testid": "kb-term-more-to-earlier" } })] : []),
    ...(expand.offered
      ? [
          row(byId(VERBS_GROUP, "expand"), {
            onSelect: () => void sendExpand(),
            ...(expand.enabled ? {} : { disabled: true, reason: expand.reason }),
            attrs: { "data-testid": "kb-term-more-expand", title: EXPAND_TITLE },
          }),
        ]
      : []),
    ...ownKeys.map((k): MenuItem => {
      const G = Icon[k.icon];
      return {
        id: `key-${k.id}`,
        label: k.label,
        icon: <G aria-hidden="true" />,
        onSelect: () => void sendOwnKey(k),
        ...(ownKeyState.enabled ? {} : { disabled: true, reason: ownKeyState.reason }),
        attrs: { "data-testid": `kb-term-more-key-${k.id}` },
      };
    }),
    row(byId(VERBS_GROUP, "fullscreen"), {
      label: fs.on ? "Exit full screen" : "Full screen",
      onSelect: fs.toggle,
      attrs: { "data-testid": "kb-term-more-fullscreen" },
    }),
    ...(fs.whole
      ? [
          row(WHOLE_FULLSCREEN_VERB, {
            ...(fs.whole.on ? { label: WHOLE_FULLSCREEN_OFF } : {}),
            onSelect: toggleWhole,
            attrs: { "data-testid": "kb-term-more-fullscreen-whole", title: fs.whole.keys },
          }),
        ]
      : []),
    ...(fs.on
      ? [
          row(HIDE_BAR_VERB, {
            onSelect: () => setHideBar(!hideBar),
            attrs: { "data-testid": "kb-term-more-hide-bar", role: "menuitemcheckbox", "aria-checked": String(hideBar) },
          }),
        ]
      : []),
    ...(moveGroup ? [row(MOVE_GROUP_VERB, { onSelect: moveGroup, attrs: { "data-testid": "kb-term-more-move-group" } })] : []),
    // A page beside this one cannot be seen in full screen.
    ...(props.onOpenBeside && !fs.on
      ? [row(byId(SPLIT_GROUP, "beside"), { onSelect: props.onOpenBeside, attrs: { "data-testid": "kb-term-more-beside" } })]
      : []),
    ...(props.onSwapSides && !fs.on
      ? [row(byId(SPLIT_GROUP, "swapSides"), { onSelect: props.onSwapSides, attrs: { "data-testid": "kb-term-more-swap" } })]
      : []),
    { rule: true },
    { heading: "View" },
    ...(alone
      ? [
          row(byId(VIEW_GROUP, "openAs"), {
            onSelect: () => setOpenAs(openAs === "conversation" ? "terminal" : "conversation"),
            attrs: { "data-testid": "kb-term-open-as", role: "menuitemcheckbox", "aria-checked": String(openAs === "conversation") },
          }),
        ]
      : []),
    row(byId(VIEW_GROUP, "colours"), {
      label: coloursLabel(look.kind),
      onSelect: () => chooseKind(props.termId, look.kind === "dark" ? "light" : "dark"),
      attrs: { "data-testid": "kb-term-colours", title: `Draw this terminal in ${look.kind === "dark" ? "light" : "dark"}` },
    }),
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
    ...(fs.on || props.onRequestEnd ? [{ rule: true } as MenuItem] : []),
    // The slim bar of full screen has no Close.
    ...(fs.on ? [row(CLOSE_VERB, { onSelect: () => closeNow(false), attrs: { "data-testid": "kb-term-more-close" } })] : []),
    ...(props.onRequestEnd
      ? [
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
      onClick: toggleConversation,
      pressed: conv.open,
      ...(inPlace ? { hint: inPlace } : {}),
      ...convOff,
    },
    {
      id: "fit",
      onClick: () => void gridActs.fit(),
      disabled: gridActs.busy,
      ...(fitAttn ? { attn: "mismatch", hint: mismatchWhy(fitAttn, sizedElsewhere) } : {}),
    },
    ...(gridActs.canRelease ? [{ id: "release" as const, onClick: () => void gridActs.release(), disabled: gridActs.busy }] : []),
    { id: "fontDown", onClick: () => font.step(-1), disabled: !font.canSmaller, tip: fontTip("Smaller") },
    { id: "fontUp", onClick: () => font.step(1), disabled: !font.canLarger, tip: fontTip("Larger") },
    {
      id: "find",
      onClick: () => {
        if (findOpen && !conv.open) closeFind();
        else openFind();
      },
      // The reader's find field is always in its bar: with the reader open this is "go to find", not a switch.
      ...(conv.open ? {} : { pressed: findOpen }),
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
    { id: "fullscreen", onClick: fs.toggle, pressed: fs.on, keys: fs.keys },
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
        onClose={leavePanel}
        ignoreEscape={terminalOwnsEscape}
        initialFocus={phonePanelFocus()}
      >
        <PhoneTerminal
          look={look}
          waitingInput={props.waitingInput}
          harness={props.harness}
          renderer={renderer}
          switcher={props.switcher}
          binding={props.binding}
          onRequestEnd={props.onRequestEnd}
          endRemove={props.endRemove}
          endPending={props.endPending}
          menuItems={props.menuItems}
          viewItems={[...(props.viewItems ?? []), coloursItem(props.termId, look.kind)]}
          onConversation={alone?.first === true ? alone.show : undefined}
          expand={expand.offered ? { state: expand, send: sendExpand } : undefined}
          extraKeys={ownKeys.length > 0 ? { keys: ownKeys, state: ownKeyState, send: sendOwnKey } : undefined}
          agentOnAlt={agentOnAlt}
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
          quiet={quiet}
          onStreamEl={bindPhoneStreamEl}
          caption={transient ?? shownCaption}
          onClose={hidePanel}
          onReconnect={() => engineRef.current?.reconnect()}
          overlayFirstConnect={firstConnect}
          announce={announce}
          history={history}
          onNeedHistory={() => engineRef.current?.loadHistory()}
          sendInput={(d) => engineRef.current?.sendInput(d) ?? false}
          heldInput={{
            held: facts.held,
            hold: (d) => engineRef.current?.hold(d) ?? false,
            send: () => engineRef.current?.sendHeld() ?? null,
            discard: () => engineRef.current?.discardHeld(),
          }}
          onFiles={(picked) => dockAttachRef.current?.(picked)}
          onPoke={() => engineRef.current?.nudge()}
          programCopy={facts.programCopy}
          termId={props.termId}
          sizeHeld={["elsewhere", "local", "other"].includes(ownerClass(chipOwner))}
          renderDrive={({ measure, view }) => (
            <DriveDock
              grid={grid}
              termId={props.termId}
              harness={props.harness}
              viewer={viewer}
              row={termRow}
              measure={measure}
              view={view}
              onTyped={() => engineRef.current?.noteTyped()}
              ownerHint={ownerHint}
              onOwner={onOwner}
              ownerKnown={!ownerStale}
              attachRef={dockAttachRef}
            />
          )}
        />
      </Sheet>,
      document.body,
    );
    // Beside the sheet, not in it: the sheet answers Tab and Escape for everything it holds.
    return (
      <>
        {sheet}
        <FullscreenPortal>{lightbox}</FullscreenPortal>
      </>
    );
  }

  return (
    <div
      className={`kb-term${shownPhase === "live" ? "" : " kb-term--idle"}${focused ? " kb-term--typing" : ""}`}
      data-testid="kb-terminal"
      data-kb-term-fullscreen={fs.on ? "" : undefined}
      data-kb-cover={fs.ownCover ? "" : undefined}
      data-kb-reader={conv.view ? (conv.view.full ? "full" : "pane") : undefined}
      style={conv.view ? ({ "--kb-reader-h": `${conv.view.height}px` } as CSSProperties) : undefined}
      ref={setPanelEl}
      // F6 anywhere in the panel but the terminal's own input (the title bar, the Conversation
      // view's bar, the Icon guide) gives the keyboard back to the terminal (barFocus.ts).
      onKeyDown={(e) => {
        if (!isLeaveKey(e) || inTerminal(e.target as Element)) return;
        e.preventDefault();
        if (!leaveAgentLarge(e.currentTarget, e.target as Element)) focusTerminal(e.currentTarget);
      }}
    >
      <TermHeader
        harness={props.harness}
        project={project}
        phase={shownPhase}
        caption={transient ?? shownCaption}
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
                    setFound(null);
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
          attrs={{ "data-bar-verb": "close" }}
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
            {fs.keys ? ` ${fs.keys} is full screen, and back.` : null}
            {fs.whole ? ` ${fs.whole.keys} is full screen with the panels, and back.` : null}
          </p>
        </div>
      ) : null}
      <WhenDoneBar termId={props.termId} count={termRow?.when_done} goOn={termRow?.go_on} place="over" />
      <KeepsColours term={termRow} place="over" />
      <SwitchedWay term={termRow} place="over" />
      <GoOnHere termId={props.termId} place="over" />
      <WayStartLine term={termRow} place="over" />
      <div className="kb-term__announce" role="status" aria-live="polite" data-testid="kb-term-announce">
        {announce}
      </div>
      <div
        className={`kb-term__pane${look.className}`}
        {...look.attrs}
        ref={paneRef}
        onPointerDown={() => engineRef.current?.nudge()}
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
        {/* AGENTLARGE: over the terminal and the Conversation view, which stay as they are. */}
        <AgentLarge termId={props.termId} />
        <TermStateOverlay
          phase={shownPhase}
          caption={shownCaption}
          exitCode={state.exitCode}
          blockedReason={state.blockedReason}
          firstConnect={firstConnect}
          onReconnect={() => engineRef.current?.reconnect()}
          onBack={closePanel}
          compact={false}
        />
        <HeldText
          held={facts.held}
          phase={state.phase}
          onSend={() => void engineRef.current?.sendHeld()}
          onDiscard={() => engineRef.current?.discardHeld()}
          giveFocus={() => termRef.current?.focus()}
        />
        <WaitingText waiting={props.waitingInput} phase={state.phase} giveFocus={() => termRef.current?.focus()} />
        <TermQuote
          term={termInst}
          termId={props.termId}
          harness={props.harness}
          copied={facts.programCopy}
          pane={paneRef}
          off={findOpen}
          coveredTo={readerBottom}
          reader={conv.open}
        />
        <AttachStatus termId={props.termId} />
        {files.over ? <DropHint /> : null}
      </div>
      <input
        ref={fileRef}
        type="file"
        multiple
        hidden
        data-testid="kb-term-file"
        onChange={(e) => {
          const picked = Array.from(e.target.files ?? []);
          // Reset, so that the same file can be chosen again.
          e.target.value = "";
          if (picked.length > 0) files.attach(picked);
        }}
      />
      {behind && !agentLarge ? (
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
