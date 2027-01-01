// One open terminal without its panel: the xterm Terminal, its connection (`session.ts`), its picture
// layer, what the program did to the screen modes, and the facts a panel shows of them.
//
// `TerminalPanel.tsx` shows an engine: `attach` moves the terminal's element into the panel and
// resumes the stream, `detach` moves it out. In between the engine is kept by `enginePool.ts`:
// output is parsed into a terminal nobody sees, so coming back shows the same screen, scroll
// position and selection at once. The element waits in one `display:none` box under `body`, where
// xterm does not draw.
//
// While no panel shows it the engine has no effect on the page: no clipboard write, no bell, no
// caption, no fit, no list read, and it refuses input. What the output of a press that comes before the
// panel (`setComing`) would have said or read waits for the panel. Only the pool disposes an engine it holds.
//
// This module is in the lazy panel chunk: nothing outside `TerminalPanel.tsx` and its hook may
// import a value from it.

import { Terminal, type IFunctionIdentifier } from "@xterm/xterm";
import { ImageAddon } from "@xterm/addon-image";
import { WebglAddon } from "@xterm/addon-webgl";
import { UnicodeGraphemesAddon } from "@xterm/addon-unicode-graphemes";
import { bellNeedsAttention, sanitizeOscTitle } from "../lib/termAttention";
import { dismissToast, toast } from "../lib/toast";
import { altStateOf, attachAltState, type AltHandle } from "./altState";
import { LEAVE_HINT, isLeaveKey, leaveTerminal } from "./barFocus";
import { osc52ClipboardText, tryWriteClipboardText } from "./clipboard";
import { convCopyAction } from "./convview/convCopy";
import { readerMove, type ReaderMove } from "./convview/readerKeys";
import { NO_AGENT_KEYS, agentKeyBytes, type AgentKeys } from "./agentKeys";
import { cleanCopy } from "./copyText";
import { noteAsleep, type EngineKind, type PooledEngine } from "./enginePool";
import { dismissJustAttached } from "./files/justAttachedStore";
import { FIT_MIN_INLINE } from "./fit";
import { TERM_FONT_FAMILY, fontGate } from "./fonts";
import { attachGfx, type GfxHandle, type OpenPicture } from "./gfx";
import { heldToSend, holdInput, type HeldInput } from "./heldInput";
import { idLinksAtRow, type IdLinkCtx } from "./idLinks";
import { inflater } from "./inflate";
import { clipboardAction, isPlainCopy, scrolledUp, selectionCovered } from "./input";
import { DROPPED_TEXT, addTypingSocket, inLine, lineBusy, tellOnce } from "./inputLine";
import { LINK_DEFER_MS, shouldOpenLink } from "./linkClick";
import { isMacLike, linkHint, linksAtRow, openExternal, openInApp } from "./links";
import { attachTerm } from "./phone/PhoneTerminal";
import { DriveError } from "./phone/driveError";
import { readFont } from "./phone/fontSteps";
import { scrollbackFor } from "./phone/scrollback";
import { profileMatchesBundle } from "./pins";
import { installReplyGuards } from "./replyGuards";
import { readScreenReader } from "./screenReaderPref";
import { TermSession, type SessionState } from "./session";
import type { ProgramCopy } from "./quote/TermQuote";
import type { HistoryState } from "./shortHistory";
import { scrollKey } from "./termWheel";
import { terminalTheme } from "./termStyles";
import { mintAhead } from "./ticketStash";
import type { ProfileFrame } from "./wire";

const TRANSIENT_MS = 2_000;
/** The keys that send the message: Enter, and in omp Ctrl+Enter, which sends it for after the turn. */
const SENDS: ReadonlySet<string> = new Set(["\r", "\u001b[13;5u"]);
/** How to select while the program has the mouse. */
const MOUSE_HINT = "Shift-drag to select (Option-drag on Mac)";
/** How long that hint stays. */
const MOUSE_HINT_MS = 6_000;
/** A terminal that is shown again reconnects this long before the panel says so: usually it is back by then. */
export const QUIET_WAKE_MS = 300;
/** xterm keeps a cell in this many bytes. */
const CELL_BYTES = 12;

export interface TermGrid {
  cols: number;
  rows: number;
}

/** What a panel renders of its engine. A new object whenever one of them changed. */
export interface EngineFacts {
  /** The stream's state. `applied` is the offset of the moment another field changed: read it nowhere. */
  state: SessionState;
  term: Terminal | null;
  grid: TermGrid | null;
  scrollback: number;
  widthActive: boolean;
  gfx: GfxHandle | null;
  /** The program's own title (OSC 0/2), sanitized. */
  progTitle: string;
  /** The viewer id the tap's hello named for this connection. */
  viewer: string | null;
  /** The view is scrolled up. */
  behind: boolean;
  /** How much of its history the terminal holds. */
  history: HistoryState;
  /** The stream was live once: a connection that is made now is not the first. */
  everLive: boolean;
  /** Kept out of sight, or shown again a moment ago and reconnecting: not worth telling the reader yet. */
  quiet: boolean;
  /** A caption that clears itself. */
  transient: string | null;
  /** Text typed while the connection was away. It waits for the reader's Send or Discard. */
  held: HeldInput | null;
  /** The last text the program put on the clipboard: it can be quoted. A new object for each copy. */
  programCopy: ProgramCopy | null;
}

/** The same text copied again within this time is the same copy. */
const SAME_COPY_MS = 1_000;

/** The facts before there is an engine, and of one that just started. */
export const IDLE_FACTS: EngineFacts = {
  state: {
    phase: "connecting",
    epoch: null,
    applied: 0,
    resets: 0,
    gaps: 0,
    attempt: 0,
    caption: "connecting",
    exitCode: null,
    blockedReason: null,
  },
  term: null,
  grid: null,
  scrollback: 0,
  widthActive: false,
  gfx: null,
  progTitle: "",
  viewer: null,
  behind: false,
  history: "whole",
  everLive: false,
  quiet: false,
  transient: null,
  held: null,
  programCopy: null,
};

/** The panel that shows the engine: what needs a mounted one. */
export interface EngineView {
  /** The box the terminal stands in now (the desktop host, or the phone view's). */
  host(): HTMLElement | null;
  /** Fit the font to the box (a phone does not). */
  refit(): void;
  /** A refit is on its way: the box may still show the old one. */
  refitPending(): void;
  /** The stream moved. With every message, so it must not render. */
  offset(applied: number): void;
  /** The terminal list may be behind the stream. */
  refreshTerms(): void;
  openPicture(picture: OpenPicture | null): void;
  bell(): void;
  /** Which id tokens are links now. */
  idLinks(): IdLinkCtx;
  /** The chords the agent on the screen reads in a form xterm does not send. `alt`: the alternate screen is up. */
  agentKeys(alt: boolean): AgentKeys;
  /** The Conversation view covers the terminal's upper part. */
  covered(): boolean;
  /** A scroll chord while it does. */
  moveReader(move: ReaderMove): void;
  /** Where the Conversation view ends (px from the top of the window); null when it is not on the page. */
  coveredTo(): number | null;
  /** The page's selection is inside the Conversation view. */
  pickedInReader(): boolean;
}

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

/**
 * xterm's IFunctionIdentifier: prefix/intermediates are OPTIONAL and validated when present (prefix
 * 0x3c-0x3f, intermediates 0x20-0x2f); every other value, the empty string included, throws. Omit
 * empty keys instead of sending them as "".
 */
function functionId(prefix: string, intermediates: string, final: string): IFunctionIdentifier {
  const id: IFunctionIdentifier = { final };
  if (prefix !== "") id.prefix = prefix;
  if (intermediates !== "") id.intermediates = intermediates;
  return id;
}

/**
 * xterm's DOM renderer measures its letters when it is made and when an option changes, and in the
 * parking box every letter is 0 px wide. One that was made there (a rebuilt terminal, or one that lost
 * its WebGL context there) would come back with its letters a cell apart: any option change, made where
 * the letters have a size, measures them again.
 */
function remeasureLetters(term: Terminal): void {
  if (!term.element?.querySelector(".xterm-rows")) return;
  const own = term.options.wordSeparator;
  term.options.wordSeparator = `${own ?? ""} `;
  term.options.wordSeparator = own;
}

/**
 * Tell when the program clears its scroll-back: ED 3 on the normal screen, or a full reset. xterm does
 * the clearing itself. A fake terminal in a test may have a parser without these hooks.
 */
function onHistoryCleared(term: Terminal, cleared: () => void): void {
  if (typeof term.parser?.registerCsiHandler !== "function") return;
  for (const id of [{ final: "J" }, { prefix: "?", final: "J" }]) {
    term.parser.registerCsiHandler(id, (params) => {
      if (params[0] === 3 && term.buffer.active.type === "normal") cleared();
      return false;
    });
  }
  term.parser.registerEscHandler({ final: "c" }, () => {
    cleared();
    return false;
  });
}

let parking: HTMLElement | null = null;
/** Where the elements of terminals nobody sees wait. In the document: xterm opens only there. */
function parkingBox(): HTMLElement {
  if (parking === null || !parking.isConnected) {
    parking = document.createElement("div");
    parking.style.display = "none";
    parking.setAttribute("data-kb-term-parking", "");
    document.body.appendChild(parking);
  }
  return parking;
}

export class TermEngine implements PooledEngine {
  private readonly session: TermSession;
  private readonly forgetSocket: () => void;
  private view: EngineView | null = null;
  private facts: EngineFacts = IDLE_FACTS;
  private readonly listeners = new Set<() => void>();
  private disposed = false;
  private parked = false;
  /**
   * What output that a press brought in early (`setComing`) has to do in the panel: done when the panel is
   * here, the newest of each kind. Null while no such output comes: a parked terminal says nothing.
   */
  private early: Map<string, () => void> | null = null;

  /** The newest stream state, `applied` included. */
  private stream: SessionState = IDLE_FACTS.state;
  private terminal: Terminal | null = null;
  private pictures: GfxHandle | null = null;
  private alt: AltHandle | null = null;
  private mouseHinted = false;
  /** The profile's palette: the theme is read again from it when the SPA's changes. */
  private profileTheme: unknown = null;
  private grid: TermGrid | null = null;
  /** When the reader last typed here (ms): a program may write the clipboard only shortly after. */
  private typedAt = 0;
  /** Rows above the bottom to go back to once a full join has brought the older history. */
  private returnTo: number | null = null;
  /** Somebody reads the history and it was short: fetch the rest as soon as the stream is live. */
  private wantsHistory = false;
  /** Drops a link that waits for its double-click interval. */
  private cancelOpen: (() => void) | null = null;
  private unbindLinks: (() => void) | null = null;
  private unbindMoves: (() => void) | null = null;
  /** How many texts the program put on the clipboard: only the newest may be offered. */
  private programCopies = 0;
  /** The toast that offers a text the browser did not let the program copy. */
  private copyOffer: number | undefined;
  /** When the program last copied. */
  private copiedAt = 0;
  private transientTimer: number | null = null;
  private quietTimer: number | null = null;

  constructor(
    readonly termId: string,
    readonly kind: EngineKind,
  ) {
    // Asked for before the fonts are: the first connection waits for whichever takes longer, not for both.
    const mint = mintAhead(termId);
    this.session = new TermSession({
      termId,
      profile: kind === "phone" ? "phone" : undefined,
      sink: {
        write: (data, done) => {
          if (this.terminal) this.terminal.write(data, done);
          else done();
        },
        reset: () => {
          this.alt?.reset();
          this.terminal?.reset();
          // T15: the buffer is empty now; the picture layer follows and returns what it held.
          this.pictures?.onReset();
        },
        resize: (cols, rows) => this.onStreamResize(cols, rows),
      },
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
        mintTicket: (_id, signal) => mint(signal),
        now: () => Date.now(),
        setTimer: (fn, ms) => window.setTimeout(fn, ms),
        clearTimer: (h) => window.clearTimeout(h as number),
        random: () => Math.random(),
        inflate: inflater(),
      },
      callbacks: {
        onState: (s) => this.onState(s),
        onTransient: (message) => this.caption(message, TRANSIENT_MS),
        onProfile: (profile) => this.onProfile(profile),
        onImageDef: (def) => this.pictures?.onImageDef(def),
        onGfxReset: (gen) => this.pictures?.onGfxReset(gen),
        onFullJoin: () => {
          this.pictures?.onFullJoin();
          // The title belongs to what the terminal showed before this join.
          this.patch({ progTitle: "" });
        },
        onSeeded: () => this.onSeeded(),
        onHistory: (history) => {
          this.patch({ history });
          if (history === "whole") this.wantsHistory = false;
          else if (history === "short") this.fetchHistorySoon();
        },
        onSizeChanged: (cols, rows, by) =>
          this.inPanel("caption", () => this.caption(`grid ${cols}x${rows} by ${by}`, TRANSIENT_MS)),
        onClipboard: (dataB64) => this.writeClipboard(`c;${dataB64}`),
        onViewer: (viewer) => this.patch({ viewer }),
      },
    });
    this.forgetSocket = addTypingSocket(termId, () => this.session.typedArrived());
    // FUTERMFIT: the first `new Terminal` must measure the real webfont, so the
    // stream opens after the (bounded) font gate. A face that arrives after
    // the bound re-assigns the family (a changed value makes xterm re-measure)
    // and refits.
    const gate = fontGate(typeof document !== "undefined" ? document.fonts : undefined);
    void gate.ready.then((inTime) => {
      if (this.disposed) return;
      this.session.start();
      if (inTime) return;
      this.view?.refitPending();
      void gate.done.then(() => {
        const term = this.terminal;
        if (this.disposed || !term) return;
        term.options.fontFamily = `${TERM_FONT_FAMILY}, monospace`;
        term.clearTextureAtlas();
        this.view?.refit();
      });
    });
  }

  // ------------------------------------------------------------ the panel's side

  getState = (): EngineFacts => this.facts;

  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn);
    return () => {
      this.listeners.delete(fn);
    };
  };

  /** The Terminal now (null before the first profile and after a dispose). */
  get term(): Terminal | null {
    return this.terminal;
  }
  get gfx(): GfxHandle | null {
    return this.pictures;
  }
  get size(): TermGrid | null {
    return this.grid;
  }
  /** The newest phase and offset, ahead of the last render. */
  get phase(): SessionState["phase"] {
    return this.stream.phase;
  }
  get applied(): number {
    return this.stream.applied;
  }

  /** Show it in `view`: the kept screen is there at once, then the missed output. */
  attach(view: EngineView): void {
    // Before anything is laid out: what was missed comes in meanwhile. After a press it is on its way already.
    if (this.parked) this.setComing(true);
    this.view = view;
    const term = this.terminal;
    if (term) {
      const host = view.host();
      if (host) {
        this.putInto(term, host);
        remeasureLetters(term);
      }
      // Settings that may have changed while no panel followed them. The theme did follow (`setTheme`),
      // and the text size is read by the refit.
      term.options.screenReaderMode = readScreenReader();
      view.refit();
    }
    view.offset(this.stream.applied);
    if (!this.parked) return;
    if (this.stream.phase === "live") this.patch({ quiet: false });
    else this.beQuiet();
    this.setParked(false);
    this.wake();
    const early = this.early;
    this.early = null;
    for (const run of early?.values() ?? []) run();
  }

  /** The panel leaves. Only its own: a late cleanup does not take the terminal from a newer panel. */
  detach(view: EngineView): void {
    if (this.view !== view) return;
    this.cancelOpen?.();
    const term = this.terminal;
    if (term) {
      // While input is still taken: a program that asked for focus reports hears that the focus went.
      term.blur();
      if (term.element) {
        // The Conversation view moves the terminal by a transform; a tooltip names a hovered link.
        term.element.style.transform = "";
        term.element.title = "";
        parkingBox().appendChild(term.element);
      }
    }
    this.view = null;
    this.wantsHistory = false;
    this.dropCopyOffer();
    this.stopTimers();
    this.patch({ transient: null, quiet: false, programCopy: null });
  }

  /** Text the reader typed. False when it is not sent; behind a request that is on its way it waits (`inputLine.ts`). */
  sendInput(data: string): boolean {
    if (this.parked) return false;
    // Somebody is at the keyboard: no reason to wait longer for the next try.
    if (this.stream.phase !== "live") this.session.nudge();
    if (lineBusy(this.termId) && this.stream.phase === "live") this.sendInLine(data);
    else if (!this.session.sendInput(data)) return false;
    this.typedAt = Date.now();
    // The message went, and the picture with it.
    if (SENDS.has(data)) dismissJustAttached(this.termId);
    return true;
  }

  /**
   * The same keys while the connection is away: what is text is kept (`facts.held`), the rest is dropped as before.
   * False where nothing is kept: a live stream (it may be a frozen one: those keys are on their way), a terminal
   * that never was live or takes no input any more.
   */
  hold(data: string): boolean {
    const { phase } = this.stream;
    if (this.parked || this.disposed || !this.facts.everLive) return false;
    if (phase === "live" || phase === "ended" || phase === "blocked") return false;
    this.session.nudge();
    const held = holdInput(this.facts.held, data);
    if (held === this.facts.held) this.caption("input dropped (not live)", TRANSIENT_MS);
    // The phone asks `sendInput` first, which has just said that the key was dropped.
    else this.patch({ held, transient: null });
    return true;
  }

  /** A key pressed in the terminal: sent, or kept while the connection is away. */
  private type(data: string): void {
    if (this.stream.phase === "live" || !this.hold(data)) this.sendInput(data);
  }

  /** The reader's "Send": into the prompt, without Enter. The text that went, or null when it could not go. */
  sendHeld(): string | null {
    const { held } = this.facts;
    if (held === null || this.terminal === null || this.stream.phase !== "live") return null;
    const text = heldToSend(held, this.terminal.modes?.bracketedPasteMode === true);
    if (text !== "" && !this.sendInput(text)) return null;
    this.patch({ held: null });
    return held.text;
  }

  discardHeld(): void {
    this.patch({ held: null });
  }

  private sendInLine(data: string): void {
    inLine(this.termId, {
      typed: true,
      empties: data === "\r" || data === "\x03" || data === "\x15" || data === "\x1b",
      overtakes: data === "\x03" ? "all" : data === "\x1b" ? "enter" : undefined,
      send: async () => {
        // The reader may look at another terminal by now: these keys were typed into this one.
        if (!this.session.sendInput(data, true)) throw new DriveError(0, null, DROPPED_TEXT);
      },
    }).catch((e: unknown) => {
      if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
    });
  }

  /** The reader typed past this engine (the phone's composer sends over REST). */
  noteTyped(): void {
    this.typedAt = Date.now();
  }

  /** "Reconnect now". */
  reconnect(): void {
    this.session.kick();
  }

  /** Fetch the older lines a short history left out; `history` in the facts says how far that is. */
  loadHistory(): void {
    this.wantsHistory = true;
    this.fetchHistory();
  }

  // ------------------------------------------------------------ the pool's side

  everLive(): boolean {
    // A refused session never goes on by itself.
    return this.facts.everLive && this.stream.phase !== "blocked";
  }

  ended(): boolean {
    return this.stream.phase === "ended";
  }

  bytes(): number {
    const term = this.terminal;
    return term ? term.buffer.normal.length * term.cols * CELL_BYTES : 0;
  }

  setParked(parked: boolean): void {
    this.parked = parked;
    // The next panel renders these facts before it attaches: it must not speak of a connection that
    // sleeps, or that a press has just woken.
    if (parked) this.patch({ quiet: true });
    this.session.setParked(parked);
  }

  setComing(coming: boolean): void {
    // Kept after a press that led nowhere: that output will not come again when the terminal is shown.
    if (coming && this.session.isQuiet()) this.early ??= new Map();
    this.session.setComing(coming);
  }

  private inPanel(kind: "caption" | "terms", run: () => void): void {
    if (this.view !== null) run();
    else this.early?.set(kind, run);
  }

  setHidden(hidden: boolean): void {
    this.session.setHidden(hidden);
  }

  quietSocket(): boolean {
    return this.session.isQuiet();
  }

  sleep(): void {
    this.session.release();
  }

  nudge(): void {
    this.session.nudge();
  }

  wake(): void {
    if (this.view !== null && this.stream.phase === "sleeping") this.beQuiet();
    this.session.kick(true);
  }

  setTheme(): void {
    const term = this.terminal;
    if (!term) return;
    const theme = terminalTheme(this.termId, this.profileTheme);
    // The event is for every terminal of the page, also when only another one changed. Setting a theme, even the
    // same one, takes back the colours the program set by itself (OSC 4, 10, 11) and lays the pictures out again.
    if (JSON.stringify(theme) === JSON.stringify(term.options.theme)) return;
    term.options.theme = theme;
    const bg = theme.background ?? "";
    const host = this.view?.host();
    if (host) host.style.background = bg;
    this.pictures?.setTheme(bg);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.early = null;
    this.dropCopyOffer();
    this.stopTimers();
    this.forgetSocket();
    this.session.dispose();
    this.disposeTerminal();
    this.view = null;
    // A panel that is still there shows an empty box.
    this.patch({ term: null, gfx: null, grid: null, transient: null, quiet: false, held: null, programCopy: null });
  }

  // ------------------------------------------------------------ inside

  /** One new snapshot and one round of notifications, when something really changed. */
  private patch(next: Partial<EngineFacts>): void {
    const keys = Object.keys(next) as Array<keyof EngineFacts>;
    if (keys.every((k) => Object.is(this.facts[k], next[k]))) return;
    this.facts = { ...this.facts, ...next };
    for (const fn of [...this.listeners]) fn();
  }

  private stopTimers(): void {
    if (this.transientTimer !== null) window.clearTimeout(this.transientTimer);
    this.transientTimer = null;
    if (this.quietTimer !== null) window.clearTimeout(this.quietTimer);
    this.quietTimer = null;
  }

  /** Say something in the title bar for a moment. Nobody reads the bar of a parked terminal. */
  private caption(message: string, ms: number): void {
    if (this.view === null) return;
    this.patch({ transient: message });
    if (this.transientTimer !== null) window.clearTimeout(this.transientTimer);
    this.transientTimer = window.setTimeout(() => {
      this.transientTimer = null;
      this.patch({ transient: null });
    }, ms);
  }

  private beQuiet(): void {
    if (this.quietTimer !== null) window.clearTimeout(this.quietTimer);
    this.quietTimer = window.setTimeout(() => {
      this.quietTimer = null;
      this.patch({ quiet: false });
    }, QUIET_WAKE_MS);
    this.patch({ quiet: true });
  }

  private onState(s: SessionState): void {
    const prev = this.stream;
    this.stream = s;
    this.view?.offset(s.applied);
    if (RENDERED_STATE.some((k) => prev[k] !== s[k])) {
      const next: Partial<EngineFacts> = { state: s };
      if (s.phase !== prev.phase) {
        if (s.phase === "live") {
          next.everLive = true;
          if (!this.parked) next.quiet = false;
        } else if (s.phase !== "sleeping" && prev.phase !== "sleeping") {
          // FUMINPANEL: the program's title belongs to one live connection: a reconnect or an ended
          // session must not keep showing the previous run's. A session that slept goes on where it was.
          next.progTitle = "";
        }
      }
      this.patch(next);
    }
    // `term.ended` refreshes the list too, but not while the event stream is down or for a terminal gone on a reconnect.
    if (s.phase === "ended" && prev.phase !== "ended") this.view?.refreshTerms();
    if (s.phase === "live") this.pictures?.markLive();
    if (s.phase === "live" && prev.phase !== "live") this.fetchHistorySoon();
    if (s.phase === "sleeping" && this.parked) noteAsleep(this);
  }

  private onProfile(profile: ProfileFrame): void {
    const term = this.terminal;
    if (!term) {
      this.build(profile);
      return;
    }
    if (
      profile.cols === term.cols &&
      profile.rows === term.rows &&
      scrollbackFor(profile, this.kind === "phone") === term.options.scrollback
    ) {
      return;
    }
    this.disposeTerminal();
    this.view?.openPicture(null);
    if (this.build(profile)) this.session.rejoinFull();
    else this.patch({ term: null, gfx: null });
  }

  private onStreamResize(cols: number, rows: number): void {
    const term = this.terminal;
    if (!term) return;
    if (term.cols !== cols || term.rows !== rows) term.resize(cols, rows);
    // Keep the chip, the observer's fit input and the fontSize in
    // step with the grid the size owner just set.
    if (this.grid === null || this.grid.cols !== cols || this.grid.rows !== rows) this.grid = { cols, rows };
    this.patch({ grid: this.grid });
    // The list row's size/owner may now be behind: one debounced refetch.
    this.inPanel("terms", () => this.view?.refreshTerms());
    this.view?.refit();
  }

  /** The history an earlier seed left out is there: back to the row the reader was at. */
  private onSeeded(): void {
    const term = this.terminal;
    const back = this.returnTo;
    this.returnTo = null;
    if (term && back !== null) term.scrollToLine(Math.max(0, term.buffer.active.baseY - back));
  }

  /** Not from inside the session: fetching replaces the connection it is busy with. */
  private fetchHistorySoon(): void {
    if (this.wantsHistory) queueMicrotask(() => this.fetchHistory());
  }

  private fetchHistory(): void {
    const term = this.terminal;
    if (!this.wantsHistory || this.view === null || term === null) return;
    if (this.facts.history !== "short" || this.stream.phase !== "live") return;
    this.wantsHistory = false;
    const buf = term.buffer.active;
    this.returnTo = buf.baseY - buf.viewportY;
    this.beQuiet();
    this.session.loadHistory();
  }

  private onScrolled(term: Terminal): void {
    const buf = term.buffer.active;
    this.patch({ behind: scrolledUp(buf) });
    if (buf.type !== "normal" || buf.baseY === 0 || buf.viewportY > 0) return;
    // At the top of a history that was cut short: fetch all of it.
    if (this.view !== null && this.facts.history === "short") this.loadHistory();
  }

  private writeClipboard(data: string): void {
    if (this.view === null) return;
    const text = osc52ClipboardText(data, this.typedAt, Date.now());
    if (text === null) return;
    // An older offer would put an older text over this one.
    this.dropCopyOffer();
    // omp writes every copy twice.
    if (text !== this.facts.programCopy?.text || Date.now() - this.copiedAt > SAME_COPY_MS) this.patch({ programCopy: { text } });
    this.copiedAt = Date.now();
    this.programCopies += 1;
    const nth = this.programCopies;
    void tryWriteClipboardText(text).then((ok) => {
      if (ok || this.view === null || nth !== this.programCopies) return;
      // The press takes the keyboard from the terminal, and the button is gone right after it: the next keys would be
      // the page's shortcuts.
      const typing = this.terminal?.element?.contains(document.activeElement) === true;
      // The program says "copied". The browser wants a press for it, so the toast has one.
      this.copyOffer = toast.info("The program copied text, but the browser did not allow it.", {
        label: "Copy",
        onClick: () => {
          this.copyOffer = undefined;
          void tryWriteClipboardText(text).then((done) => {
            if (!done) toast.err("Could not copy to the clipboard");
          });
          if (typing && this.view !== null) this.terminal?.focus();
        },
      });
    });
  }

  private dropCopyOffer(): void {
    if (this.copyOffer !== undefined) dismissToast(this.copyOffer);
    this.copyOffer = undefined;
  }

  private putInto(term: Terminal, host: HTMLElement): void {
    attachTerm(term, host);
    // The host paints the terminal's own background (no second black).
    host.style.background = term.options.theme?.background ?? "";
  }

  private disposeTerminal(): void {
    this.unbindLinks?.();
    this.unbindLinks = null;
    this.cancelOpen = null;
    this.unbindMoves?.();
    this.unbindMoves = null;
    this.pictures?.dispose();
    this.pictures = null;
    this.alt?.dispose();
    this.alt = null;
    this.terminal?.dispose();
    this.terminal = null;
  }

  /** Build the Terminal the profile describes, in the panel's box, or in the parking one while nobody looks. */
  private build(profile: ProfileFrame): boolean {
    if (!profileMatchesBundle(profile)) {
      this.session.block("viewer build differs from session profile");
      return false;
    }
    const phone = this.kind === "phone";
    const scrollback = scrollbackFor(profile, phone);
    const term = new Terminal({
      cols: profile.cols,
      rows: profile.rows,
      scrollback,
      scrollOnEraseInDisplay: true,
      // ALTSCREEN1: with a program's mouse tracking on, Option-drag selects on a Mac (Shift-drag elsewhere).
      macOptionClickForcesSelection: true,
      allowProposedApi: true,
      convertEol: false,
      cursorBlink: false,
      cursorInactiveStyle: "outline",
      // Initial size only; the panel's fit picks the real one from the host.
      fontSize: phone
        ? readFont()
        : Math.max(
            FIT_MIN_INLINE,
            parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--fs-md")) || 14,
          ),
      fontFamily: TERM_FONT_FAMILY,
      theme: terminalTheme(this.termId, profile.theme),
      // BANSI — nothing illegible whatever a programme paints; bold stays
      // bold (the bright slots are explicit); box/block glyphs are drawn.
      minimumContrastRatio: 4.5,
      drawBoldTextInBrightColors: false,
      customGlyphs: true,
      // BA11Y — xterm's own accessibility tree, a browser-local choice.
      screenReaderMode: readScreenReader(),
    });
    this.profileTheme = profile.theme;
    const host = this.view?.host();
    if (host) this.putInto(term, host);
    else attachTerm(term, parkingBox());
    // TERMUI: the terminal's input says how to leave it by keyboard (every other key is the program's).
    if (!phone) term.element?.querySelector(".xterm-helper-textarea")?.setAttribute("aria-description", LEAVE_HINT);
    term.loadAddon(new UnicodeGraphemesAddon());
    const width = term.unicode.versions.find((k) => /grapheme/i.test(k));
    if (!width) {
      this.session.block("width table unavailable");
      term.dispose();
      return false;
    }
    term.unicode.activeVersion = width;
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
    this.pictures = attachGfx(term, {
      compact: scrollback <= 20_000,
      bg: term.options.theme?.background ?? "",
      onOpenPicture: (p) => this.view?.openPicture(p),
    });
    this.wireParser(term);
    this.wireKeys(term);
    this.wireLinks(term);
    this.keepSelection(term);
    term.onScroll(() => this.onScrolled(term));
    term.onWriteParsed(() => this.patch({ behind: scrolledUp(term.buffer.active) }));
    term.onTitleChange((t) => this.patch({ progTitle: sanitizeOscTitle(t) }));
    term.onBell(() => {
      if (this.view === null) return;
      const active = document.activeElement;
      const termFocused = document.hasFocus() && !!(active && term.element?.contains(active));
      if (bellNeedsAttention({ hidden: document.hidden, termFocused })) this.view.bell();
    });
    term.onData((data) => this.type(data));
    term.onBinary((bytes) => void this.sendInput(bytes));
    this.terminal = term;
    this.grid = { cols: profile.cols, rows: profile.rows };
    this.view?.refit();
    this.patch({ term, gfx: this.pictures, grid: this.grid, scrollback, widthActive: true, behind: false });
    return true;
  }

  private wireParser(term: Terminal): void {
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
      this.writeClipboard(data);
      return true;
    });
    onHistoryCleared(term, () => this.session.historyCleared());
    // ALTSCREEN1: parser-derived alt/mouse state (module-local, never TanStack); the hint says how
    // to select once a full-screen program has taken the mouse (desktop only, once per terminal).
    this.alt = attachAltState(term, (s) => {
      if (!s.alt || s.mouse === "none" || this.kind === "phone" || this.mouseHinted) return;
      // The header's caption slot says it, not the status sentence: that one is a chip over the
      // grid's top right corner, where the full-screen program has just started to draw.
      this.inPanel("caption", () => {
        this.mouseHinted = true;
        this.caption(MOUSE_HINT, MOUSE_HINT_MS);
      });
    });
  }

  private wireKeys(term: Terminal): void {
    term.attachCustomKeyEventHandler((ev) => {
      // TERMUI: F6 is the reader's key, never the program's: it moves focus out of the terminal
      // (which takes Tab, Shift+Tab and Esc for the program) to the first control of the title bar.
      if (isLeaveKey(ev)) {
        if (ev.type === "keydown") {
          ev.preventDefault();
          const host = this.view?.host();
          if (host) leaveTerminal(host);
        }
        return false;
      }
      // xterm consults this handler for keydown, keypress AND keyup. A
      // Shift+Enter must be swallowed on all three (the keypress would
      // otherwise still emit a bare \r), but the CSI-u is sent once, on
      // the keydown.
      if (ev.key === "Enter" && ev.shiftKey && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        if (ev.type === "keydown") {
          ev.preventDefault();
          this.sendInput("\u001b[13;2u");
        }
        return false;
      }
      // The agent's own chords (Ctrl+Enter, Ctrl+Shift+O and so on), once and on the keydown for the same reason.
      const own = agentKeyBytes(ev, this.view?.agentKeys(altStateOf(term).alt) ?? NO_AGENT_KEYS);
      if (own !== null) {
        if (ev.type === "keydown") {
          ev.preventDefault();
          this.type(own);
        }
        return false;
      }
      const covered = this.view?.covered() === true;
      // CVVIEW: while the Conversation view covers the terminal, the scroll chords move the view.
      const move = covered ? readerMove(ev) : null;
      if (move !== null) {
        if (ev.type === "keydown") {
          ev.preventDefault();
          this.view?.moveReader(move);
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
      if (covered && (ev.key === "c" || ev.key === "C") && this.view?.pickedInReader()) {
        if (convCopyAction(ev, true) === "copy") {
          ev.preventDefault();
          const picked = window.getSelection()?.toString() ?? "";
          if (picked) this.copy(picked, null);
          return false;
        }
      }
      // A selection that the Conversation view hides wholly is not one the reader can mean: Ctrl/Cmd+C
      // drops it and is ^C.
      if (covered && isPlainCopy(ev) && selectionCovered(term, this.view?.coveredTo() ?? null)) term.clearSelection();
      // Copy only with a selection (else Ctrl/Cmd+C stays ^C); Ctrl/Cmd+Shift+C is never ^C. Ctrl/Cmd+V,
      // with or without Shift, is left to the browser's paste event (a preventDefault would stop that
      // too): files go to `useTerminalPaste`, text to xterm. A full-screen program without the mouse
      // (vim, nano, less) keeps the key without Shift.
      const { alt, mouse } = altStateOf(term);
      const action = clipboardAction(ev, term.hasSelection(), alt && mouse === "none");
      if (action === "copy") {
        if (ev.type === "keydown") {
          ev.preventDefault();
          const sel = term.getSelection();
          // Copied: clear the selection once the write LANDED, so the next
          // Ctrl/Cmd+C has none and is ^C. A refused write keeps it and says so.
          if (sel) this.copy(cleanCopy(sel, term.getSelectionPosition?.()?.start.x ?? 0), () => term.clearSelection());
          else if (mouse === "none") this.caption("Nothing is selected", TRANSIENT_MS);
          else this.caption(`Nothing is selected. ${MOUSE_HINT}`, MOUSE_HINT_MS);
        }
        return false;
      }
      return action !== "paste";
    });
  }

  private copy(text: string, onDone: (() => void) | null): void {
    void tryWriteClipboardText(text).then((ok) => {
      if (this.disposed) return;
      if (ok) onDone?.();
      else if (this.view !== null) toast.err("Could not copy to the clipboard");
    });
  }

  /**
   * A program that asked for every mouse move (?1003, the full-screen agents) gets a report for each, and xterm takes
   * a report for typing, which clears the selection: a text selected with Shift-drag was gone before Ctrl+C, and the
   * key stopped the agent. While something is selected, moves without a button stay with the reader. A click, the
   * wheel and a key go through, and clear it.
   */
  private keepSelection(term: Terminal): void {
    const el = term.element;
    const onMove = (e: MouseEvent): void => {
      if (e.buttons === 0 && term.hasSelection() && altStateOf(term).mouse !== "none") e.stopPropagation();
    };
    el?.addEventListener("mousemove", onMove, true);
    this.unbindMoves = () => el?.removeEventListener("mousemove", onMove, true);
  }

  private wireLinks(term: Terminal): void {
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
    this.cancelOpen = cancelPending;
    // TERMURLCLICK: the link press listener and a pending deferred open, released with the terminal.
    this.unbindLinks = () => {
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
      // The phone opens by tap in its own scroller, labelled links too;
      // a synthesized plain click must not open a second time.
      if (this.kind === "phone") return;
      cancelPending();
      pendingOpen = window.setTimeout(() => {
        pendingOpen = null;
        // A selection that appeared during the deferral (a drag that began on the link) wins.
        if (!term.hasSelection()) open();
      }, LINK_DEFER_MS);
    };
    const setTitle = (t: string): void => {
      if (term.element) term.element.title = t;
    };
    const hintNow = (): string => linkHint(isMacLike(navigator), altStateOf(term).mouse === "none");
    // Labelled links (OSC 8). Without a handler xterm asks with a dialog before it opens one. The label can say
    // anything, so the tooltip shows the address. xterm offers http and https only (`allowNonHttpProtocols` is off).
    term.options.linkHandler = {
      activate: (e, uri) => activateWith(e, () => openExternal(uri, window)),
      hover: (_e, uri) => setTitle(`${uri}\n${hintNow()}`),
      leave: () => setTitle(""),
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
        const ids = this.view ? idLinksAtRow(src, y - 1, term.cols, this.view.idLinks()) : [];
        const all = [
          ...found.map((l) => ({
            range: { start: l.start, end: l.end },
            text: l.url,
            activate: (e: MouseEvent, text: string) => activateWith(e, () => openExternal(text, window)),
            // Say how a link opens (native tooltip; the phone opens a link by tap in its
            // own scroller instead). A plain click opens unless the application has the mouse.
            // An address the program broke over rows is shown whole: how it was joined is a guess.
            hover: () => {
              const hint = hintNow();
              setTitle(l.broken ? `${l.url}\n${hint}` : hint);
            },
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
  }
}
