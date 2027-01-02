// T17 — the phone view of one terminal: Watch (pointer scroller, pinch,
// horizontal pan over the real session grid) and Read (native scroll and
// selection over a snapshot of the buffer).
//
// Instance ownership: the `Terminal`, its socket and the reconnect state
// live in the engine `TerminalPanel` shows, ABOVE the mobile/desktop switch.
// This view only attaches the xterm element into its own host (`attachTerm`) and never
// disposes it, so a rotation across the mobile breakpoint re-parents the
// view without a reconnect or a re-seed.
//
// Read-only by construction: stdin is disabled, the helper textarea can
// never raise the soft keyboard, and nothing here writes to the socket or
// resizes the grid (the grid owner changes with the later composer unit).
// The renderer is the DOM one on a phone (the panel skips the WebGL addon
// when it creates the terminal on a phone-sized viewport).

import { cloneElement, isValidElement, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import type { Terminal } from "@xterm/xterm";
import type { HeldInput } from "../heldInput";
import { HeldText } from "../HeldText";
import { WaitingText, type WaitingInput } from "../WaitingText";
import type { HistoryState } from "../shortHistory";
import { ReadView } from "./ReadView";
import { PhoneFindBar } from "./PhoneFindBar";
import { PhoneFindContext, type PhoneFind } from "./phoneFind";
import { phoneFullscreenAvailable } from "../fullscreen";
import { isCroppedX } from "../cropHint";
import { FULLSCREEN_FAILED, useFullscreen, useToggleOrSay } from "../useFullscreen";
import { FONT_STEPS, stepFont } from "./scrollerCore";
import { readFont, writeFont } from "./fontSteps";
import { drawFont, relayoutWrap, usePhoneScroller, type ScrollTerm } from "./usePhoneScroller";
import { referenceCell } from "../fitHost";
import { cellSpan } from "../fitWindow";
import { useKept } from "./fitKept";
import { wholeFont, type PhoneMeasure } from "./fitPhone";
import type { FitView } from "./useKeptFit";
import { InputDebugStrip, InputProxy, createDebugLog, type ProxyHandle } from "./InputProxy";
import { DEFAULT_VARIANT, inputDebugEnabled, readVariant, writeVariant, type ProxyVariant } from "./inputProxy";
import { createFollowGate } from "./cursorFollow";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { DirectInputContext, type DirectInput } from "./directInput";
import { createDirectLine } from "./directLine";
import { createStickyMods } from "./stickyMods";
import { usePhoneDirectPref } from "./phoneDirectPref";
import { useCursorFollow } from "./useCursorFollow";
import { TermHeader } from "../TermHeader";
import { MoreSheet, restoreFocusAfterMore, type ExtraKeyRows } from "./MoreSheet";
import type { ExpandState } from "../expandKey";
import { MoreActionsContext, createMoreActions } from "./moreActions";
import type { MoreItem } from "./moreItem";
import type { StatusChip } from "../statusChips";
import type { TerminalLook } from "../useTerminalLook";
import { TermStateOverlay } from "../TermStateOverlay";
import { useTouchGuard } from "../useScrollPin";
import { useTermRail } from "../rail/context";
import { useIdLinkDispatch } from "../useIdLinkGate";
import { usePhoneConvView, type PhoneConvTerm } from "./usePhoneConvView";
import { useVisualHeight } from "./useVisualHeight";
import { toast } from "../../lib/toast";
import { quoteOnPrompt } from "../quote/quote";
import { tellQuotePlace } from "../quote/quotePlace";
import { quoteRefusal } from "../quote/quoteText";
import { TermQuote, type ProgramCopy } from "../quote/TermQuote";
import { altStateOf } from "../altState";
import { agentKeysNow, findScreenNote, readScreenNote } from "../harnessCaps";
import "./phone.css";

const NO_CHIPS: StatusChip[] = [];

/** Why Read did not open: another program lies over the agent. */
const READ_COVERED = "Read is unavailable in a full-screen program";
/** How long the note about Read or Find on the alternate screen stays: long enough to read two sentences. */
const ALT_NOTE_MS = 6000;

export type PhoneMode = "watch" | "read";

/** The slice of the xterm Terminal this view uses (a fake in the dom test). */
export type PhoneTerm = ScrollTerm & {
  readonly cols: number;
  readonly textarea?: HTMLTextAreaElement | undefined;
  readonly buffer: Terminal["buffer"];
  readonly options: { fontSize?: number; disableStdin?: boolean; scrollback?: number };
  /** PHIN0: the terminal's private modes (xterm 6); absent in a fake. */
  readonly modes?: { readonly bracketedPasteMode?: boolean; readonly applicationCursorKeysMode?: boolean };
  open(parent: HTMLElement): void;
  scrollToBottom(): void;
  onScroll?(cb: () => void): { dispose(): void };
  onWriteParsed?(cb: () => void): { dispose(): void };
  refresh?(start: number, end: number): void;
  /** PHIN1: cursor-follow also listens to the cursor moving (xterm 6 has it; a fake may not). */
  onCursorMove?(cb: () => void): { dispose(): void };
  /** PHIN1: the terminal's own selection, for the proxy's Ctrl/Cmd+C. */
  hasSelection?(): boolean;
  getSelection?(): string;
  /** PHONEMIN: Find marks the current match with the terminal's own selection (a fake may not have it). */
  select?(column: number, row: number, length: number): void;
  clearSelection?(): void;
};

export interface PhoneProfile {
  cols: number;
  rows: number;
}

export interface PhoneStream {
  phase: string;
  applied: number;
  resets: number;
  gaps: number;
  /** BSTATE: the state overlay's words (the panel passes its whole session state). */
  exitCode?: number | null;
  blockedReason?: string | null;
  attempt?: number;
}

export interface PhoneTerminalProps {
  /** The harness name the title row shows (default "Terminal"). */
  harness?: string;
  /** FSR2: this terminal's renderer; a `"fullscreen"` Claude has no Conversation view, a `"fullscreen"` omp has. */
  renderer?: "fullscreen";
  /** The first message of a new project, until its tool is ready. */
  waitingInput?: WaitingInput;
  /** The terminal's own colours, for the box that holds its screen and its Conversation view. */
  look?: TerminalLook;
  term: PhoneTerm | null;
  profile: PhoneProfile | null;
  /** The panel creates the xterm into this host (it exists before the term does). */
  hostRef: { current: HTMLDivElement | null };
  mode: PhoneMode;
  onMode: (m: PhoneMode) => void;
  stream: PhoneStream;
  /** Shown again a moment ago and reconnecting: the title bar and the state card say nothing of it yet. */
  quiet?: boolean;
  /**
   * TERMPERF: the element that carries the stream attributes (null when it unmounts). An owner that
   * passes this writes `data-kb-term-offset` on it itself, with every stream message and without a
   * render; `stream.applied` is then not rendered. Must keep its identity (it is used as a ref).
   */
  onStreamEl?: (el: HTMLElement | null) => void;
  caption: string;
  onClose?: () => void;
  /** BSTATE: "Reconnect now" on the state overlay (the session's kick). */
  onReconnect?: () => void;
  /** BSTATE: true until the stream has been live once (first connect shows the connecting card). */
  overlayFirstConnect?: boolean;
  /** BSTATE: the sentence the one polite status region says (the panel derives it). */
  announce?: string;
  /** PHUI-TERM: the host's terminal switcher, rendered as the title bar's first icon button (icon-only, opens a sheet). */
  switcher?: ReactNode;
  /** PHUI-TERM: the presumed-binding chip, rendered in the name block's second line. */
  binding?: ReactNode;
  /** PHUI-TERM: the host's End-with-confirm (the More sheet's last row). Absent: no End row. */
  onRequestEnd?: () => void;
  /** That row removes an ended terminal, and is off while the request is on its way. */
  endRemove?: boolean | undefined;
  endPending?: boolean | undefined;
  /** PHUI-TERM: rows the host adds to the More sheet. */
  menuItems?: MoreItem[];
  /** The More sheet's rows about which view the terminal has. */
  viewItems?: readonly MoreItem[];
  /** The Conversation icon leaves for the conversation alone, instead of opening the view over the terminal. */
  onConversation?: () => void;
  /** TERMEXPAND: the More sheet's Expand output row (absent when the harness does not offer it). */
  expand?: { state: ExpandState; send: () => boolean };
  /** The More sheet's rows of the agent's own keys (absent when it has none). */
  extraKeys?: ExtraKeyRows;
  /** The alternate screen of this terminal is the agent's own: a tap on an address there opens it. */
  agentOnAlt?: boolean;
  /** PHUI-TERM: the bound session is blocked on the operator (the panel reads the live-status beat). */
  needsYou?: boolean;
  /** PHUI-TERM: the live row says the agent is working. */
  working?: boolean;
  /** PHUI-TERM: context window used, 0..100, or null. */
  contextPct?: number | null;
  /** BHEAD: the terminal's working-directory basename, shown beside the harness. */
  project?: string;
  /** TERMUI: the program's own title (OSC 0/2). Not shown in the phone bar: the header remembers it per terminal. */
  progTitle?: string;
  /** BHEAD: the typed live status chips (the panel header's single home, D7). */
  chips?: StatusChip[];
  /** How much of its history the terminal holds (default: all of it), for Find and Read. */
  history?: HistoryState;
  /** Find or Read needs the rest of a short history. */
  onNeedHistory?: () => void;
  /**
   * T18 — the Drive dock, rendered below the Watch grid (kept mounted, only
   * hidden, in Read mode so a half-typed message survives a mode switch).
   * `measure` reports the visible Watch area and one cell for "Fit to phone".
   */
  renderDrive?: (api: { measure: () => PhoneMeasure | null; view: FitView | undefined; fullscreen: boolean }) => ReactNode;
  /** The terminal a fit is remembered for (default: the one of the page around it). */
  termId?: string;
  /** Somebody else holds the grid: a kept fit does not take it again, so the text stays as small as the width asks. */
  sizeHeld?: boolean;
  /**
   * PHIN0: one WS input frame (false when it was not sent). Used while the
   * `kb.term.phoneDirect` pref is on (the default; a stored `0` opts out);
   * without it (or with the pref off) the view is the read-only one, untouched.
   */
  sendInput?: (data: string) => boolean;
  /** What was typed while the connection was away, and what to do with it. Absent: such text is dropped. */
  heldInput?: PhoneHeld;
  /** The reader touched the terminal: look for the connection now, if it waits for its next try. */
  onPoke?: () => void;
  /** The last text the program copied by itself. */
  programCopy?: ProgramCopy | null;
  /** ATTACH: files pasted while the grid's own input has the keyboard. */
  onFiles?: (files: File[]) => void;
}

export interface PhoneHeld {
  held: HeldInput | null;
  hold: (data: string) => boolean;
  /** The text that went into the prompt, or null when it could not go. */
  send: () => string | null;
  discard: () => void;
}

function safeLocalStorage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

/**
 * Put the xterm into `host`: `open()` exactly once for a terminal that has
 * never been opened, else move its existing element (xterm must not be
 * opened twice).
 */
export function attachTerm(term: Pick<PhoneTerm, "element" | "open">, host: HTMLElement): void {
  const el = term.element;
  if (!el) {
    term.open(host);
  } else if (el.parentElement !== host) {
    host.appendChild(el);
  }
}

function setAttr(el: HTMLElement, name: string, value: string | number | undefined): void {
  if (value === undefined) {
    if (el.hasAttribute(name)) el.removeAttribute(name);
    return;
  }
  const s = String(value);
  if (el.getAttribute(name) !== s) el.setAttribute(name, s);
}

/**
 * The dock types over REST too, past `send` below: its `onTyped` also ends "reading history" for the cursor
 * follow. The dock is built by the panel, so the seam is the element's own prop.
 */
function withNoteKey(node: ReactNode, noteKey: () => void): ReactNode {
  if (!isValidElement<{ onTyped?: () => void }>(node)) return node;
  const orig = node.props.onTyped;
  return cloneElement(node, {
    onTyped: () => {
      noteKey();
      orig?.();
    },
  });
}

export function PhoneTerminal(props: PhoneTerminalProps) {
  const { term, profile, hostRef, mode, onMode, stream, onStreamEl, caption, onClose, renderDrive, harness, switcher, binding, onRequestEnd, menuItems, expand, needsYou, working, contextPct, project, progTitle, chips, sendInput, onReconnect, overlayFirstConnect, announce } = props;
  const shownPhase = props.quiet === true ? "live" : stream.phase;
  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [viewport, setViewport] = useState<HTMLDivElement | null>(null);
  const bindViewport = useCallback(
    (el: HTMLDivElement | null): void => {
      setViewport(el);
      onStreamEl?.(el);
    },
    [onStreamEl],
  );
  // The size the reader chose. What is drawn is smaller while a kept fit could not show whole rows at it.
  const [font, setFont] = useState<number>(() => readFont());
  const chooseFont = (px: number): void => {
    writeFont(px);
    setFont(px);
  };
  const [drawn, setDrawn] = useState(font);
  // The width of the view, in CSS px, with the ratio it was read at.
  const [box, setBox] = useState("");
  // The height the watch area has: less while the keyboard is up.
  const [room, setRoom] = useState(0);
  const [behind, setBehind] = useState(false);
  // The grid is wider than the screen (Watch pans it until Fit to phone).
  const [cropped, setCropped] = useState(false);
  const termRef = useRef(term);
  termRef.current = term;
  // PHUI-TERM: the More sheet and the phone-local registry the dock, key bar and quick replies register into.
  const [moreActions] = useState(createMoreActions);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreBtn = useRef<HTMLButtonElement | null>(null);
  // Whether More was opened with the keyboard on its button (a tap leaves the focus where it was).
  const moreFromButton = useRef(false);
  const openMore = useCallback((): void => {
    moreFromButton.current = document.activeElement === moreBtn.current;
    setMoreOpen(true);
  }, []);
  const closeMore = useCallback((): void => {
    restoreFocusAfterMore(moreBtn.current, moreFromButton.current);
    setMoreOpen(false);
  }, []);
  // PHINPREF: the direct-typing pref is a live store (Settings and the dock's switch flip it; `?direct=` seeds it).
  const [directPref] = usePhoneDirectPref();
  const proxyOn = directPref && sendInput !== undefined && mode === "watch";
  const debugLog = useMemo(
    () => (directPref && typeof window !== "undefined" && inputDebugEnabled(window.location.search) ? createDebugLog() : null),
    [directPref],
  );
  const [variant, setVariant] = useState<ProxyVariant>(() => (directPref ? readVariant(safeLocalStorage()) : DEFAULT_VARIANT));
  useEffect(() => {
    const next = directPref ? readVariant(safeLocalStorage()) : DEFAULT_VARIANT;
    setVariant((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next));
  }, [directPref]);
  const proxyHandle = useRef<ProxyHandle | null>(null);
  // PHONEMIN: Find (opened from the dock's Commands sheet) is Watch-only; Read keeps the browser's own find.
  const [findOpen, setFindOpen] = useState(false);
  const find = useMemo<PhoneFind>(() => ({ open: () => setFindOpen(true) }), []);
  useEffect(() => {
    if (mode !== "watch" || !term) setFindOpen(false);
  }, [mode, term]);
  // PHIN2: the sticky Ctrl latch and the typed-line mirror live as long as the view and are shared by
  // the proxy and the key bar (through the context below), so both feed ONE ordered input path.
  const confirm = useConfirmOptional();
  const [mods] = useState(() => createStickyMods());
  const [line] = useState(() => createDirectLine());
  const rail = useTermRail();
  // The panels lie over the screen's lower half: the focus is not handed to the proxy here, so the soft
  // keyboard stays as it is, up or down.
  const { openPanels } = rail;
  const panelsFromMore = (): void => {
    setMoreOpen(false);
    openPanels?.(moreBtn.current);
  };
  line.configure(harness || "", confirm, rail.termId || undefined);
  const sendRef = useRef(sendInput);
  sendRef.current = sendInput;
  const convKeyRef = useRef<() => void>(() => {});
  const send = useCallback(
    (d: string): boolean => {
      const ok = sendRef.current?.(d) ?? false;
      if (!ok) mods.release();
      // A real keystroke ends "reading history": the cursor follow may snap to the bottom again.
      else convKeyRef.current();
      return ok;
    },
    [mods],
  );
  const direct = useMemo<DirectInput | null>(
    () =>
      proxyOn
        ? {
            send,
            mods,
            appCursor: () => termRef.current?.modes?.applicationCursorKeysMode === true,
            harness: harness || "",
            confirm,
            line,
          }
        : null,
    [proxyOn, send, mods, harness, confirm, line],
  );
  // The latch never outlives what it was armed for: Read mode, a stream that is not live, unmount.
  useEffect(() => {
    if (!proxyOn || stream.phase !== "live") mods.release();
  }, [proxyOn, stream.phase, mods]);
  useEffect(() => () => mods.release(), [mods]);
  // PHONEMIN2: the typed text lives in two mirrors (the proxy core's value and the shared line). When the
  // socket that carried it goes away they describe text the new session never saw: forget both, once per
  // live -> not-live transition (a Backspace or the /bg guard must not act on a stale line).
  const wasLive = useRef(false);
  useEffect(() => {
    const live = stream.phase === "live";
    if (wasLive.current && !live) {
      // Not gated on the proxy being on: a drop in Read mode must not leave a line a later Watch trusts.
      proxyHandle.current?.reset();
      line.reset();
      mods.release();
    }
    // What was typed meanwhile is kept apart (HeldText): the program has none of it, so nothing of it can be replaced there.
    if (!wasLive.current && live) line.elsewhere();
    wasLive.current = live;
  }, [stream.phase, line, mods]);
  // PHINPREF: turning the pref off drops what the proxy armed (the latch) and forgets the typed-line mirror.
  useEffect(() => {
    if (directPref) return;
    mods.release();
    line.reset();
  }, [directPref, mods, line]);
  // PHIN1: the Watch box (what cursor-follow keeps the cursor inside), the proxy's focus
  // and the 2 s "the operator is panning" gate shared by the scroller and the follow.
  const [watch, setWatch] = useState<HTMLDivElement | null>(null);
  const [proxyFocused, setProxyFocused] = useState(false);
  const [followGate] = useState(() => createFollowGate({ now: () => performance.now() }));
  // FUTERMFULL — the browser's own full screen of the whole page, only where it
  // has it (Android Chrome). No cover here (the 100dvh sheet is the maximum)
  // and no Escape lock (the phone has no Esc key to hold).
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const fs = useFullscreen(root, true);
  // SCROLLPIN: a drag that starts on the chrome never scrolls or rubber-bands the page.
  useTouchGuard(root);
  // The Conversation view (sid, harness and terminal id come from the shell's rail context).
  const agent = rail.harness || harness || "";
  const conv = usePhoneConvView({
    term: term as unknown as PhoneConvTerm | null,
    watch,
    mode,
    harness: agent,
    renderer: props.renderer,
    termId: rail.termId,
    sid: rail.sid || undefined,
    presumed: !!rail.presumed,
  });
  convKeyRef.current = conv.noteKey;
  const watchBox = useMemo(() => ({ current: watch }), [watch]);
  const { termId } = rail;
  useEffect(() => (termId ? tellQuotePlace(termId, { focus: () => proxyHandle.current?.focus() }) : undefined), [termId]);
  // From Read the prompt is not on the page: the screen comes first, with what is typed into, then the quote.
  const quoteFromRead = (text: string): void => {
    const refused = quoteRefusal(text, agent, termRef.current?.modes?.bracketedPasteMode ?? null);
    if (refused !== null) return void toast.info(refused);
    window.getSelection()?.removeAllRanges();
    flushSync(() => onMode("watch"));
    quoteOnPrompt(termId, agent, text);
  };
  const canFullscreen = typeof document !== "undefined" && phoneFullscreenAvailable(document);
  // A refused requestFullscreen (no user activation, a policy) leaves no state change at all:
  // say so after a short grace instead of failing silently.
  const [fsNote, setFsNote] = useState<string | null>(null);
  // ALTSCREEN1: Read walks the normal screen's buffer, which a full-screen program is covering. Say so, do not
  // open a stale transcript. FSR2: an agent that is full screen itself is named, with where its history is; Find
  // then says the same as it opens. The note clears itself.
  const [altNote, setAltNote] = useState<string | null>(null);
  useEffect(() => {
    if (altNote === null) return;
    const id = window.setTimeout(() => setAltNote(null), ALT_NOTE_MS);
    return () => window.clearTimeout(id);
  }, [altNote]);
  const ownScreen = props.renderer === "fullscreen";
  const requestMode = useCallback(
    (m: PhoneMode): void => {
      if (m === "read" && altStateOf(termRef.current).alt) {
        setAltNote(ownScreen ? readScreenNote(agent) : READ_COVERED);
        return;
      }
      onMode(m);
    },
    [onMode, ownScreen, agent],
  );
  useEffect(() => {
    if (findOpen && ownScreen && altStateOf(termRef.current).alt) setAltNote(findScreenNote(agent));
  }, [findOpen, ownScreen, agent]);
  const readAltState = useCallback(() => altStateOf(termRef.current), []);
  // Bytes that do not come from the typing field: a tap, a swipe, a row of the More sheet. They can move the cursor.
  const beside = useCallback((sent: boolean | undefined): boolean => {
    if (sent === true) line.elsewhere();
    return sent === true;
  }, [line]);
  const sendAlt = useCallback((bytes: string): void => void beside(sendInput?.(bytes)), [sendInput, beside]);
  useEffect(() => {
    if (fs.on) setFsNote(null);
  }, [fs.on]);
  const toggleOrSay = useToggleOrSay(fs, () => setFsNote(FULLSCREEN_FAILED));
  const toggleFullscreen = (): void => {
    setFsNote(null);
    toggleOrSay();
  };

  // Attach (open once, else re-parent) and force read-only while mounted.
  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!term || !host) return;
    attachTerm(term, host);
    const prevStdin = term.options.disableStdin;
    term.options.disableStdin = true;
    const ta = term.textarea;
    const prev = ta
      ? { readOnly: ta.readOnly, inputMode: ta.inputMode, tabIndex: ta.tabIndex, disabled: ta.disabled }
      : null;
    if (ta) {
      ta.readOnly = true;
      ta.inputMode = "none";
      ta.tabIndex = -1;
      // xterm focuses it on every press. That took the focus from the input that has the soft keyboard: a tap
      // closed the keyboard and asked for it again, and the two could end with it closed.
      ta.disabled = true;
    }
    return () => {
      // The terminal outlives this view: give it back as we found it. (It may
      // already be disposed when the panel itself is closing.)
      try {
        term.options.disableStdin = prevStdin ?? false;
      } catch {
        // disposed terminal: nothing left to restore
      }
      if (ta && prev) {
        ta.readOnly = prev.readOnly;
        ta.inputMode = prev.inputMode;
        ta.tabIndex = prev.tabIndex;
        ta.disabled = prev.disabled;
      }
    };
  }, [term, hostRef]);

  // The test-contract attributes: written only when the value changed.
  const refresh = useCallback((): void => {
    const t = termRef.current;
    if (!t || !viewport || !wrap) return;
    const b = t.buffer.active;
    // Read before anything is written: the layout is computed at most once.
    const pan = Math.round(wrap.scrollLeft);
    setAttr(viewport, "data-kb-term-vy", b.viewportY);
    setAttr(viewport, "data-kb-term-base", b.baseY);
    setAttr(viewport, "data-kb-term-len", b.length);
    setAttr(viewport, "data-kb-term-font", t.options.fontSize);
    setAttr(viewport, "data-kb-term-cols", t.cols);
    setAttr(viewport, "data-kb-term-rows", t.rows);
    setAttr(viewport, "data-kb-term-sl", pan);
    setBehind(b.viewportY < b.baseY);
  }, [viewport, wrap]);
  // Output and a finger's drag ask many times per frame, each time after the screen was written to: one
  // look per frame is enough, and it does not force a layout for each write.
  const frame = useRef(0);
  const refreshSoon = useCallback((): void => {
    if (frame.current !== 0) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      refresh();
    });
  }, [refresh]);

  useEffect(() => {
    if (!term) return;
    refresh();
    const subs = [term.onScroll?.(refreshSoon), term.onWriteParsed?.(refreshSoon)];
    wrap?.addEventListener("scroll", refreshSoon, { passive: true });
    return () => {
      for (const s of subs) s?.dispose();
      wrap?.removeEventListener("scroll", refreshSoon);
      if (frame.current !== 0) cancelAnimationFrame(frame.current);
      frame.current = 0;
    };
  }, [term, wrap, refresh, refreshSoon]);

  // Whether the grid is wider than the screen: no output changes that, only the grid, the text size
  // and the box, so it is measured with those.
  const measureCrop = useCallback((): void => {
    if (!viewport || !wrap) return;
    const width = wrap.clientWidth;
    const over = isCroppedX({ scrollWidth: viewport.scrollWidth, clientWidth: width });
    setCropped(over);
    if (!(width > 0)) return;
    // A grid as wide as the view is never left panned by what was there before it.
    if (!over && wrap.scrollLeft !== 0) wrap.scrollLeft = 0;
    setBox(`${width}@${window.devicePixelRatio}`);
    setRoom(wrap.parentElement?.clientHeight ?? 0);
  }, [viewport, wrap]);

  // The kept fit's first hand (`fitPhone.ts`): the text is drawn no larger than lets every column of the grid be
  // in view. Looked at when the grid, the chosen size or the view changed, never per write.
  const keptId = props.termId ?? rail.termId ?? "";
  const kept = useKept(keptId) !== null;
  const held = kept && props.sizeHeld === true;
  const wholeAt = useCallback(
    (px: number): number => {
      const t = termRef.current;
      const width = wrap?.clientWidth ?? 0;
      if (!kept || !t || !wrap || !(width > 0)) return px;
      return wholeFont(px, (size) => {
        const cell = referenceCell(t, wrap, {}, size);
        return cell === null ? null : cellSpan(t.cols, cell.w, cell.dpr) <= width;
      });
    },
    [wrap, kept],
  );
  const refit = useCallback((): void => {
    const t = termRef.current;
    // Watch only: a hidden xterm cannot measure its cells.
    if (!t || mode !== "watch") return;
    const px = wholeAt(font);
    if (drawFont(t, wrap, px)) t.refresh?.(0, Math.max(0, t.rows - 1));
    // The height an earlier size wrote follows the rows of this grid.
    else if (wrap && wrap.style.height !== "") relayoutWrap(t, wrap);
    setDrawn(px);
    refresh();
    measureCrop();
  }, [wholeAt, font, mode, wrap, refresh, measureCrop]);
  const refitFrame = useRef(0);
  const refitRef = useRef(refit);
  refitRef.current = refit;
  const refitSoon = useCallback((): void => {
    if (refitFrame.current !== 0) return;
    refitFrame.current = requestAnimationFrame(() => {
      refitFrame.current = 0;
      refitRef.current();
    });
  }, []);
  // Back from another app, and after the Conversation view came or went: whatever moved meanwhile is put right.
  const convOpen = conv.open;
  useEffect(() => {
    refitSoon();
  }, [convOpen, refitSoon]);
  useEffect(() => {
    const onShown = (): void => {
      if (document.visibilityState === "visible") refitSoon();
    };
    document.addEventListener("visibilitychange", onShown);
    return () => {
      document.removeEventListener("visibilitychange", onShown);
      if (refitFrame.current !== 0) cancelAnimationFrame(refitFrame.current);
      refitFrame.current = 0;
    };
  }, [refitSoon]);
  useEffect(() => {
    if (!term || !wrap) return;
    measureCrop();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      measureCrop();
      refitSoon();
    });
    ro.observe(wrap);
    if (wrap.parentElement) ro.observe(wrap.parentElement);
    // The rendered grid: its box follows the text size and the columns, some of it a frame later.
    const screen = term.element?.querySelector(".xterm-screen");
    if (screen) ro.observe(screen);
    return () => ro.disconnect();
  }, [term, wrap, measureCrop, refitSoon]);

  // A grid change (Fit to phone, another viewer's take) changes the width the pan
  // has to cover; the screen repaints after the resize, so look again shortly after.
  useEffect(() => {
    const id = window.setTimeout(() => refitRef.current(), 100);
    return () => window.clearTimeout(id);
  }, [profile?.cols, profile?.rows]);

  const dispatchOn = useIdLinkDispatch();
  usePhoneScroller({
    term: mode === "watch" ? term : null,
    wrap,
    viewport,
    onLongPress: () => requestMode("read"),
    idLinks: () => ({ dispatchEnabled: dispatchOn, boundSid: rail.presumed ? undefined : rail.sid || undefined }),
    ...(sendInput ? { onAltInput: sendAlt, altState: readAltState, agentOnAlt: props.agentOnAlt } : {}),
    onActivity: refreshSoon,
    onFont: setFont,
    ...(kept
      ? {
          sizeFor: (px: number) => {
            const whole = wholeAt(px);
            // Somebody else holds the grid: a size that cannot be shown is not chosen, and the one before stays.
            return { chosen: held && whole < px ? font : px, drawn: whole };
          },
        }
      : {}),
    onManual: () => {
      followGate.noteManual();
      conv.noteReading();
    },
    ...(proxyOn ? { onTapFocus: () => proxyHandle.current?.focus() } : {}),
  });

  // PHIN1: with direct typing on and the proxy focused, the cursor cell stays visible above the keyboard.
  // It never snaps the viewport to the bottom while the operator reads history (a drag); a keystroke or a
  // send lets it snap.
  useCursorFollow({ term, wrap, watch, enabled: proxyOn && proxyFocused, gate: followGate, shouldSnap: conv.shouldSnap });

  // Apply the chosen font to the grid (Watch only: a hidden xterm cannot
  // measure its cells) and re-measure the wrapper height.
  useEffect(() => {
    if (!term || mode !== "watch") return;
    refit();
    term.refresh?.(0, Math.max(0, term.rows - 1));
  }, [term, mode, refit]);

  // Keyboard never resizes the pty: lay out from the visual viewport only.
  useVisualHeight(root);

  // T18 — what "Fit to phone" fills: the wrapper's visible width and the Watch
  // area's allocated height, over the cell xterm renders at the phone's own font
  // (the desktop fit's `referenceCell`: one home for xterm's rounding). Measured
  // on demand (a press on Fit, and a kept fit's look once the view has settled),
  // at the chosen size, also while a smaller one is drawn.
  const measure = useCallback((): PhoneMeasure | null => {
    const t = termRef.current;
    const shown = t?.options.fontSize;
    if (!t || !wrap || shown === undefined) return null;
    const cell = referenceCell(t, wrap, {}, kept ? font : shown) ?? referenceCell(t, wrap, {}, shown);
    if (!cell) return null;
    return { visibleWidth: wrap.clientWidth, visibleHeight: wrap.parentElement?.clientHeight ?? 0, cell };
  }, [wrap, font, kept]);
  const fitView = useMemo<FitView | undefined>(() => (box === "" || mode !== "watch" ? undefined : { box, font, height: room }), [box, font, room, mode]);

  // The size the stepper steps from. While somebody else holds the grid it ends at what shows whole rows.
  const stepFrom = held ? drawn : font;
  const fontIdx = FONT_STEPS.indexOf(stepFrom as (typeof FONT_STEPS)[number]);
  const largerIsCut = moreOpen && held && wholeAt(stepFont(stepFrom, 1)) < stepFont(stepFrom, 1);
  return (
    <MoreActionsContext.Provider value={moreActions}>
    <div className="kb-term-phone" data-kb-term-root="" data-testid="kb-terminal" ref={setRoot}>
      <TermHeader
        compact
        harness={harness || "Terminal"}
        project={project}
        phase={shownPhase}
        progTitle={progTitle}
        chips={chips ?? NO_CHIPS}
        phone={{
          needsYou: needsYou ?? false,
          working: working ?? false,
          contextPct: contextPct ?? null,
          caption,
          grid: profile,
          cropped: cropped && mode === "watch",
          switcher,
          binding,
          mode,
          onMode: requestMode,
          conversation: props.onConversation
            ? { open: false, toggle: props.onConversation }
            : conv.offered
              ? {
                  open: conv.open,
                  toggle: () => {
                    // The view lies over the live terminal: from Read mode the icon goes there first.
                    if (mode === "read") onMode("watch");
                    conv.toggle();
                  },
                }
              : undefined,
          moreOpen,
          onMore: () => (moreOpen ? closeMore() : openMore()),
          moreRef: moreBtn,
          onClose,
        }}
      />
      <div className={`kb-term-phone__watch${props.look?.className ?? ""}`} {...props.look?.attrs} hidden={mode === "read"} ref={setWatch} onPointerDown={props.onPoke}>
        {altNote !== null ? (
          <span className="kb-term-phone__crop kb-term-phone__note" data-testid="kb-term-phone-alt-note" role="status">
            {altNote}
          </span>
        ) : null}
        {fsNote !== null ? (
          <span className="kb-term-phone__crop kb-term-phone__note" data-testid="kb-term-phone-fs-note" role="status">
            {fsNote}
          </span>
        ) : null}
        <div className="kb-term-phone__wrap" ref={setWrap}>
          <div
            className="kb-term-phone__viewport"
            data-kb-term-viewport=""
            data-kb-term-phase={stream.phase}
            data-kb-term-offset={onStreamEl ? undefined : stream.applied}
            data-kb-term-resets={stream.resets}
            data-kb-term-gaps={stream.gaps}
            ref={bindViewport}
          >
            <div className="kb-term-phone__host" ref={hostRef} />
            {proxyOn && term && viewport ? (
              <InputProxy
                key={`${variant.send}/${variant.sentinel}/${variant.attrs}`}
                term={term}
                viewport={viewport}
                variant={variant}
                send={send}
                hold={props.heldInput?.hold}
                mods={mods}
                line={line}
                harness={harness || ""}
                confirm={confirm}
                agentKeys={() => agentKeysNow(harness || "", props.renderer, altStateOf(termRef.current).alt)}
                onFiles={props.onFiles}
                handleRef={proxyHandle}
                onFocusChange={setProxyFocused}
                log={debugLog ?? undefined}
              />
            ) : null}
          </div>
        </div>
        {behind && mode === "watch" ? (
          <button
            type="button"
            className="kb-term-phone__btn kb-term-phone__jump"
            data-testid="kb-term-phone-jump"
            onClick={() => {
              term?.scrollToBottom();
              refresh();
            }}
          >
            Jump to latest
          </button>
        ) : null}
        <div className="kb-term__announce" role="status" aria-live="polite" data-testid="kb-term-announce">
          {announce ?? ""}
        </div>
        <TermStateOverlay
          phase={shownPhase}
          caption={caption}
          exitCode={stream.exitCode ?? null}
          blockedReason={stream.blockedReason ?? null}
          firstConnect={overlayFirstConnect ?? true}
          onReconnect={onReconnect}
          onBack={onClose}
          compact
        />
        {conv.view}
        {termId && mode === "watch" ? (
          <TermQuote term={term} termId={termId} harness={agent} copied={props.programCopy ?? null} pane={watchBox} off={findOpen || conv.open} phone />
        ) : null}
        {props.heldInput ? (
          <HeldText
            held={props.heldInput.held}
            phase={stream.phase}
            onSend={() => {
              const sent = props.heldInput?.send() ?? null;
              // The guard of a typed `/bg` reads the line as if it had been typed now.
              if (sent !== null) line.feed(sent.replace(/\s*\n\s*/g, " "));
              line.elsewhere();
            }}
            onDiscard={() => {
              props.heldInput?.discard();
              line.elsewhere();
            }}
          />
        ) : null}
        <WaitingText waiting={props.waitingInput} phase={stream.phase} />
      </div>
      {proxyOn && debugLog ? (
        <InputDebugStrip
          log={debugLog}
          variant={variant}
          onVariant={(v) => {
            setVariant(v);
            writeVariant(safeLocalStorage(), v);
          }}
        />
      ) : null}
      {findOpen && mode === "watch" && term ? (
        <PhoneFindBar term={term} history={props.history} onNeedHistory={props.onNeedHistory} onClose={() => setFindOpen(false)} restoreFocus={() => (proxyOn ? proxyHandle.current?.focus() : undefined)} />
      ) : null}
      {mode === "read" && term ? (
        <ReadView
          read={() => termRef.current?.buffer.normal ?? term.buffer.normal}
          fontSize={font}
          cols={profile?.cols ?? term.cols}
          history={props.history}
          onNeedHistory={props.onNeedHistory}
          onWatch={() => onMode("watch")}
          onQuote={termId ? quoteFromRead : undefined}
        />
      ) : null}
      {renderDrive ? (
        <div hidden={mode === "read"}>
          <PhoneFindContext.Provider value={mode === "watch" && term ? find : null}>
            <DirectInputContext.Provider value={direct}>{withNoteKey(renderDrive({ measure, view: fitView, fullscreen: fs.on }), conv.noteKey)}</DirectInputContext.Provider>
          </PhoneFindContext.Provider>
        </div>
      ) : null}
      {moreOpen ? (
        <MoreSheet
          onClose={closeMore}
          store={moreActions}
          grid={profile}
          cropped={cropped && mode === "watch"}
          font={{
            size: stepFrom,
            canDown: fontIdx !== 0,
            canUp: fontIdx !== FONT_STEPS.length - 1 && !largerIsCut,
            down: () => chooseFont(stepFont(stepFrom, -1)),
            up: () => chooseFont(stepFont(stepFrom, 1)),
          }}
          fullscreen={{ available: canFullscreen, on: fs.on, toggle: toggleFullscreen }}
          readMode={conv.offered ? { on: mode === "read", toggle: () => requestMode(mode === "read" ? "watch" : "read") } : undefined}
          toDock={mode === "read" ? () => onMode("watch") : undefined}
          onPanels={openPanels ? panelsFromMore : undefined}
          onRequestEnd={onRequestEnd}
          endRemove={props.endRemove}
          endPending={props.endPending}
          viewItems={props.viewItems}
          menuItems={menuItems}
          expand={expand && { ...expand, send: () => beside(expand.send()) }}
          extraKeys={props.extraKeys && { ...props.extraKeys, send: (...a) => beside(props.extraKeys?.send(...a)) }}
        />
      ) : null}
    </div>
    </MoreActionsContext.Provider>
  );
}
