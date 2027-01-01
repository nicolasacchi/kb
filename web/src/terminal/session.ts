// T14 — the pure stream/connection machine for one terminal panel.
//
// A reducer over injected effects (`mintTicket`, `openSocket`, `now`,
// `setTimer`, `random`, and the `TermSink` that reaches the xterm
// instance), so all join/resume/backoff behaviour is unit-testable in
// node without xterm. Frame semantics implement the kb-term/1
// contract as pinned by T7/T12:
//
//   * A `seed` frame arrives on a full join. Only then is
//     `term.reset()` queued (in write order) and `applied` set to
//     `seed.offset` (the stream position X the tap captured the seed
//     at; live bytes continue from exactly X) once the seed payload is
//     written. Seed payload binary frames all carry
//     `offset == seed.offset`, so they are written without advancing
//     `applied` per chunk. A chunk larger than the remaining seed
//     length (a straddle) is a protocol error: close and rejoin FULL.
//   * On a resume (no seed), data frames advance `applied` exactly:
//     `off == applied` writes and advances; `off < applied` skips the
//     rewind overlap and writes the rest; `off > applied` is a GAP —
//     the socket is closed, the next join is FULL (no `from`), the
//     held `applied` is discarded, and `gaps++`.
//   * `hello.epoch` differing from the stored epoch discards the held
//     `applied`; the next connect omits `from`.
//   * A resume connect carries `?from=<applied>&epoch=<hello.epoch>` (plus
//     `&mseq=<newest marker seq applied>` once one was seen): the tap
//     resumes from its ring only when that epoch is the one it is on,
//     else it full-joins (seed) and this client resets as above.
//   * A phone's session adds `&profile=phone` to every connect, so any full
//     join sends the shorter history. A desktop's URL never names a profile.
//   * A new session asks for the last SHORT_HISTORY lines only
//     (`&history=2000`), so its first screen is there soon. A seed that left
//     older lines out says `partial`: the history is then "short" until
//     `loadHistory` has joined again for all of it, or the program cleared its
//     history. A session that once had all of it asks for all of it from then
//     on. The state follows the write queue, like everything a reader sees.
//   * A browser that can expand compressed frames says so on every connect
//     (`&deflate=1`). `inflate.ts` then puts plain frames, in the order they
//     arrived, in front of everything here: offsets and lengths are always
//     those of the plain bytes. After one frame that did not expand the session
//     asks for plain frames.
//   * `resize` is applied inside the write queue, after prior writes.
//   * The write queue hands the sink ONE BATCH at a time. Payloads that
//     arrive while a batch is in flight are collected and written
//     back-to-back (queue order, no copy) once it completes, with the
//     completion callback on the last one, so xterm parses the whole
//     batch in one task instead of one timer task per message. A step
//     (reset / resize) seals the batch: it runs only after every write
//     queued before it completed, and before any write queued after it.
//     A batch holds at most WRITE_BATCH_MAX_PAYLOADS payloads and
//     WRITE_BATCH_MAX_BYTES bytes (always at least one payload).
//     `applied` advances when a payload is queued, as before. A disposed
//     session drops whatever is still queued and writes nothing more.
//   * `exit{code,offset}` ends the stream permanently (no reconnect).
//   * Reconnect delay is `min(10_000, 250 * 2^attempt)` ±20% jitter;
//     `attempt` resets only after a connection stayed live ≥ 5 s.
//     Every attempt mints a NEW ticket (single-use, ~30 s TTL).
//     Ticket 404 → `blocked` ("terminal disabled"); 403 → `blocked`
//     ("not permitted"); never retried. Close 1012 (server restart)
//     uses the same backoff as any unexpected close. Unmount closes
//     the socket with 1000, cancels timers, and mints no further
//     tickets.
//   * Liveness is the FIRST_FRAME_WATCHDOG_MS no-frame watchdog between
//     socket open and the first frame of that connection (hello counts). In
//     steady state there is no polling timer: T12's relay pings the browser at
//     the WS layer every 25 s (browsers answer Pong automatically), so
//     `onclose` is the usual signal. That only covers the browser leg, so a
//     kick (visible / online / pageshow) after > 8 s of silence sends one
//     app-level `ping` to a tap that advertised `pong` on hello and rejoins by
//     resume if nothing arrives in 2.5 s (FUTERMLIVE).
//   * A tab hidden for 3 min releases its socket (close 1000, phase
//     "sleeping", no caption churn); the next kick rejoins by resume.
//   * PARKED: the terminal is kept but nobody looks at it (`enginePool.ts`).
//     Input is refused, a kick does nothing, and a lost connection is not
//     replaced: the session goes to "sleeping" and resumes when it is shown.
//     A tap that said `park` on hello is told to stop sending meanwhile.
//   * COMING (`setComing`): still parked, but a press says it is about to be shown.
//     The tap is told to go on at once, so what was missed is on its way while the
//     page changes. Nothing else of a parked session changes, and a press that led
//     nowhere parks it again, never in the middle of a seed: the kept screen would
//     stay half written.
//   * A seed names the newest marker it covers (`mseq`), so the first resume
//     after it does not replay every old grid size. A tap that does not say so
//     replays them, each at its own offset: one below the seed's offset is in
//     the seed and is skipped. (Not one below the resume offset: such a tap can
//     send bytes ahead of a marker that lies among them, and a connection cut
//     between the two still owes that marker.)
//   * A terminal on screen waits QUICK_MAX_BACKOFF_MS at most between two tries for
//     the first QUICK_MS without a connection, then longer and longer again; one in
//     a hidden tab has the plain growth from the start. A sign that the network is
//     back, or a key or press of the reader (`nudge`), brings the next try forward,
//     never closer than NUDGE_GAP_MS to the one before it. One try runs at a time,
//     and each costs one ticket.
//   * At most QUEUE_MAX_BYTES wait for the terminal. Past that the connection
//     is closed and resumed, from what was queued, once most of it is parsed.
//   * Mint failures: an edge-auth lapse (401, a redirect, an untyped 403)
//     settles in "expired" until a kick; fetch TypeError = "offline" (retried);
//     a 404 terminal-not-found after the session was live is "ended".

import {
  decodeBinaryFrame,
  encodeBinaryInput,
  encodeInput,
  encodePark,
  encodePing,
  encodeUnpark,
  inputPieces,
  parseTextFrame,
  WireProtocolError,
  type ImageDefFrame,
  type ProfileFrame,
  type ServerTextFrame,
} from "./wire";
import { inOrder, type Inflate } from "./inflate";
import { SHORT_HISTORY, type HistoryState } from "./shortHistory";
import { TermsApiError, wsUrl } from "../api/terms";

export type Phase =
  | "connecting"
  | "live"
  | "reconnecting"
  | "ended"
  | "blocked"
  // FUTERMLIVE: the socket was released after ~3 min hidden (quiet; rejoins by resume on show).
  | "sleeping"
  // FUTERMLIVE: the edge-auth session lapsed; no timers run until a kick re-mints.
  | "expired";

export interface SessionState {
  phase: Phase;
  epoch: string | null;
  applied: number;
  resets: number;
  gaps: number;
  attempt: number;
  caption: string;
  exitCode: number | null;
  blockedReason: string | null;
}

/** One live WebSocket, as the machine sees it. */
export interface SessionSocket {
  send(data: string): void;
  close(code?: number): void;
}

export interface SocketHandlers {
  onMessageBinary(frame: Uint8Array): void;
  onMessageText(text: string): void;
  /** `reason` is the close frame's reason string (may be empty). */
  onClose(code: number, reason?: string): void;
}

export interface SessionEffects {
  openSocket(url: string, handlers: SocketHandlers): SessionSocket;
  mintTicket(termId: string, signal?: AbortSignal): Promise<{ ticket: string }>;
  now(): number;
  setTimer(fn: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
  random(): number;
  /** Expands a compressed frame. Left out where the browser cannot: frames then come plain. */
  inflate?: Inflate;
}

/** The term-side surface the machine drives (xterm instance, or a fake in tests). */
export interface TermSink {
  /**
   * `done` fires once `data` is parsed. The payloads of one batch are written
   * back-to-back and only the last one's `done` is awaited, so writes must
   * complete in the order they were issued (xterm's write buffer does).
   */
  write(data: Uint8Array, done: () => void): void;
  reset(): void;
  resize(cols: number, rows: number): void;
}

export interface SessionCallbacks {
  onState(state: SessionState): void;
  onProfile?(profile: ProfileFrame): void;
  onImageDef?(def: ImageDefFrame): void;
  /** T15 — a `gfxreset` frame (kitty delete-all): the pictures stay addressable. */
  onGfxReset?(gen: number): void;
  /**
   * T15 — fired on the first frame of a FULL join (nothing applied yet: a
   * fresh connect, a stale epoch, a gap or a cut seed), before that join's
   * `imagedef` frames. Never fired for a resume (`from=` with a held offset).
   */
  onFullJoin?(): void;
  onSizeChanged?(cols: number, rows: number, by: string): void;
  onClipboard?(dataB64: string): void;
  /**
   * T18 — fired on every `hello` with the viewer id this socket joined the tap
   * under (null from an older tap that does not name it). The phone Drive layer
   * sends it on its REST input calls so the tap can tell which device typed.
   */
  onViewer?(viewer: string | null): void;
  /** The seed of a full join is parsed: the terminal shows all of it. */
  onSeeded?(): void;
  /** The terminal holds another part of its history now. After a seed: once it is parsed. */
  onHistory?(history: HistoryState): void;
  /** Transient caption-only notice (e.g. dropped input while not live). */
  onTransient?(message: string): void;
}

export interface TermSessionOptions {
  termId: string;
  /** A phone's session: every connect asks for the shorter history. */
  profile?: "phone";
  /** The small terminal of a run of this one, instead of the terminal itself. */
  run?: string;
  sink: TermSink;
  effects: SessionEffects;
  callbacks: SessionCallbacks;
}

// Must exceed the tap's join wait (3000 ms default: a full join waits
// for twin quiescence before writing anything) plus handshake time.
const FIRST_FRAME_WATCHDOG_MS = 6000;
const LIVE_BEFORE_RESET_MS = 5000;
const BASE_BACKOFF_MS = 250;
const MAX_BACKOFF_MS = 10_000;
/** The longest wait of a terminal on screen ... */
export const QUICK_MAX_BACKOFF_MS = 1500;
/** ... while it has been without a connection for less than this. Then the wait doubles from there. */
export const QUICK_MS = 120_000;
/** A try that was asked for (`nudge`) starts no sooner than this after the start of the one before it. */
export const NUDGE_GAP_MS = 1000;
/** FUTERMLIVE: silence longer than this makes a visibility/online kick probe a live socket. */
const PROBE_AFTER_SILENCE_MS = 8000;
/** FUTERMLIVE: no frame this long after a ping means the socket is half-open. */
const PROBE_TIMEOUT_MS = 2500;
/** Input typed longer ago than this on a connection that is gone is no longer in doubt: the reader has seen the drop. */
const TYPED_DOUBT_MS = 5000;
/** FUTERMLIVE: a tab hidden this long releases its socket (frees a viewer slot). */
const HIDDEN_RELEASE_MS = 180_000;
/** FUTERMLIVE: consecutive closes before any frame arrived that earn the "cannot reach" caption. */
const PRE_HELLO_FAILS_CAPTION = 3;
/** One batch handed to the sink holds at most this many payload bytes (a larger payload goes alone). */
export const WRITE_BATCH_MAX_BYTES = 256 * 1024;
/** One batch handed to the sink holds at most this many payloads. */
export const WRITE_BATCH_MAX_PAYLOADS = 64;

/** More payload than this waiting for the terminal closes the connection (a flood it cannot keep up with). */
export const QUEUE_MAX_BYTES = 32 * 1024 * 1024;
/** The connection comes back once no more than this is waiting. */
const QUEUE_RESUME_BYTES = 4 * 1024 * 1024;

/** One entry of the write-order queue: payload bytes, or a step (reset / resize). */
type QueueItem = Uint8Array | (() => void);

const noop = (): void => {};

/**
 * Reconnect delay for the given attempt: `min(max, 250 ms * 2^attempt)`
 * with +/-20% jitter (`random()` in [0,1); 0.5 gives exactly the base).
 */
export function nextDelay(attempt: number, random: () => number, max: number = MAX_BACKOFF_MS): number {
  const base = Math.min(max, BASE_BACKOFF_MS * 2 ** Math.max(0, attempt));
  return Math.round(base * (1 + (random() - 0.5) * 0.4));
}

export class TermSession {
  private readonly termId: string;
  private readonly profile: "phone" | undefined;
  private readonly run: string | undefined;
  private readonly sink: TermSink;
  private readonly fx: SessionEffects;
  private readonly cb: SessionCallbacks;

  private phase: Phase = "connecting";
  private epoch: string | null = null;
  /** Newest marker `seq` applied in this epoch (resize/imagedef/...); 0 = none. */
  private mseq = 0;
  private applied = 0;
  private resets = 0;
  private gaps = 0;
  private attempt = 0;
  private exitCode: number | null = null;
  private blockedReason: string | null = null;
  /** The tap advertised the pong capability on this connection's hello. */
  private pongCapable = false;
  private lastHeardAt = 0;
  /** The socket generation that carried input nobody has proven to have arrived, and when it was typed last. */
  private typedGen: number | null = null;
  private typedAt = 0;
  /** Pings sent and pongs heard on this socket. A tap answers each ping, in order. */
  private pingsSent = 0;
  private pongsHeard = 0;
  /** Whoever waits for the pong with this number (`typedArrived`). */
  private pongAwaited: { nth: number; heard(): void } | null = null;
  /** What `typedArrived` promised last, until it is settled. */
  private arriving: Promise<boolean> | null = null;
  /** True once any frame arrived on the current socket generation. */
  private heardThisSocket = false;
  private preHelloFails = 0;
  /** Why the current reconnect is happening, shown in the caption ("slow link"). */
  private reconnectReason: string | null = null;
  private everLive = false;
  private endedGone = false;

  private socket: SessionSocket | null = null;
  private socketGen = 0;
  private disposed = false;
  private mintAbort: AbortController | null = null;
  /** A frame did not expand: ask for plain ones from the next connect on. */
  private inflateBroken = false;

  private watchdog: unknown = null;
  private liveResetTimer: unknown = null;
  private reconnectTimer: unknown = null;
  /** When `reconnectTimer` is due. */
  private nextTryAt = 0;
  /** The caption counts a second down. */
  private countTimer: unknown = null;
  /** When the newest try started. */
  private lastTryAt = -Infinity;
  /** Since when a terminal on screen looks for a connection; null once it was live. */
  private cutAt: number | null = null;
  /** Tries after QUICK_MS: each one doubles the wait. */
  private slowTries = 0;
  private probeTimer: unknown = null;
  private hiddenTimer: unknown = null;
  // The tab is currently hidden (set by setHidden); a released session must not wake while true.
  private hidden = false;
  /** Nobody looks at this terminal (set by setParked). */
  private parked = false;
  /** Parked, and told to go on because it is about to be shown (set by setComing). */
  private coming = false;
  /** The tap advertised `park` on this connection's hello, and was asked to stop sending. */
  private parkCapable = false;
  private parkSent = false;
  private history: HistoryState = "whole";
  /** Every full join asks for the whole history from now on. */
  private wantsWhole = false;

  // Seed bookkeeping: the seed payload chunks all carry seed.offset.
  private seeding = false;
  /** Where this epoch's last seed was taken (0 = none yet): it covers every marker below. */
  private seedOffset = 0;
  private seedLen = 0;
  private seedWritten = 0;
  private seedPartial = false;

  // Write-order queue: reset/resize apply after prior writes' callbacks.
  private readonly writeQueue: QueueItem[] = [];
  /** Payload bytes in `writeQueue`. */
  private queuedBytes = 0;
  /** Closed because too much was waiting: `drain` reconnects when enough of it is gone. */
  private awaitDrain = false;
  /** A drain is scheduled or running, or a batch is in flight: arrivals only queue. */
  private draining = false;

  constructor(opts: TermSessionOptions) {
    this.termId = opts.termId;
    this.profile = opts.profile;
    this.run = opts.run;
    this.sink = opts.sink;
    this.fx = opts.effects;
    this.cb = opts.callbacks;
  }

  getState(): SessionState {
    let caption: string;
    if (this.phase === "blocked") caption = `blocked: ${this.blockedReason ?? "unknown"}`;
    else if (this.phase === "ended") {
      caption = this.endedGone ? "ended" : this.exitCode === null ? "exited" : `exited (code ${this.exitCode})`;
    } else if (this.phase === "expired") caption = "signed out, reload";
    else if (this.phase === "reconnecting") {
      // No timer: the try is under way.
      const left = this.reconnectTimer === null ? null : this.nextTryAt - this.fx.now();
      caption = left === null ? "reconnecting now" : `reconnecting in ${Math.max(1, Math.ceil(left / 1000))}s`;
      if (this.preHelloFails >= PRE_HELLO_FAILS_CAPTION) caption = `cannot reach terminal, retrying (${caption})`;
      else if (this.reconnectReason !== null) caption += ` (${this.reconnectReason})`;
    } else caption = this.phase;
    return {
      phase: this.phase,
      epoch: this.epoch,
      applied: this.applied,
      resets: this.resets,
      gaps: this.gaps,
      attempt: this.attempt,
      caption,
      exitCode: this.exitCode,
      blockedReason: this.blockedReason,
    };
  }

  start(): void {
    if (this.disposed || this.isSettled()) return;
    this.phase = "connecting";
    void this.connect();
  }

  /**
   * The browser says the network is back (`online`, a `pageshow` bfcache
   * restore, the tab turning visible): when a reconnect is waiting out its
   * backoff, skip the remaining delay ONCE. A live, connecting, ended or
   * blocked session is left alone; the attempt counter still advances, so a
   * flapping trigger cannot reset the backoff. A parked session is left alone
   * too, unless the caller is about to show it (`toShow`).
   */
  kick(toShow = false): void {
    if (this.disposed || this.isSettled() || (this.parked && !toShow)) return;
    if (this.phase === "sleeping" && this.hidden) return; // online/pageshow while hidden: stay released
    if (this.phase === "sleeping" || this.phase === "expired") {
      // Wake: one mint, a resume join from the applied offset (connect() computes it).
      this.phase = "connecting";
      this.emit();
      void this.connect();
      return;
    }
    if (this.reconnectTimer === null) {
      this.probe();
      return;
    }
    this.tryNow();
  }

  /**
   * The network may be back (the event stream is, or a request got through), or the
   * reader pressed a key or the terminal itself: do not wait out the delay. Any number
   * of these may come, so the try keeps NUDGE_GAP_MS from the one before it. Nothing
   * for a terminal that is not on screen, and nothing where no try is waiting: what
   * the server refused stays refused, and a try under way goes on.
   */
  nudge(): void {
    if (this.disposed || this.parked || this.hidden || this.reconnectTimer === null) return;
    const now = this.fx.now();
    const at = this.lastTryAt + NUDGE_GAP_MS;
    if (at <= now) this.tryNow();
    else if (at < this.nextTryAt) {
      this.armReconnect(at - now);
      this.emit();
    }
  }

  /** The try that was waited for. */
  private tryNow(): void {
    this.clearReconnect();
    this.attempt += 1;
    this.emit();
    void this.connect();
  }

  /**
   * FUTERMLIVE: a live socket that has been silent longer than
   * PROBE_AFTER_SILENCE_MS gets one `ping`; the tap answers `pong` (only a tap
   * that advertised the capability on hello is probed, so a legacy tap is
   * never reconnect-looped). No frame of any kind within PROBE_TIMEOUT_MS
   * means the socket is half-open: close it and rejoin by resume from
   * `applied` (attempt 0, no re-seed, no grid change).
   */
  private probe(): void {
    if (this.phase !== "live" || this.socket === null || !this.pongCapable) return;
    if (this.probeTimer !== null) return;
    if (this.fx.now() - this.lastHeardAt <= PROBE_AFTER_SILENCE_MS) return;
    const gen = this.socketGen;
    const pingAt = this.fx.now();
    this.ping(this.socket);
    this.probeTimer = this.fx.setTimer(() => {
      this.probeTimer = null;
      if (this.disposed || gen !== this.socketGen || this.phase !== "live") return;
      // Any frame heard since the ping proves the socket alive (the cancel in
      // `heard` can lose a race with a timer already queued).
      if (this.lastHeardAt >= pingAt) return;
      this.closeForRejoin();
      this.attempt = 0;
      this.reconnectReason = null;
      this.phase = "reconnecting";
      this.emit();
      void this.connect();
    }, PROBE_TIMEOUT_MS);
  }

  private ping(socket: SessionSocket): void {
    this.pingsSent += 1;
    try {
      socket.send(encodePing());
    } catch {
      // A throwing send is a dead socket: whoever waits for the pong times out.
    }
  }

  /**
   * FUTERMLIVE: the tab hid / showed. Hidden for HIDDEN_RELEASE_MS releases the
   * socket quietly (close 1000, phase "sleeping", no reconnect caption); the
   * next kick rejoins by resume. A short hide only arms and clears a timer.
   */
  setHidden(hidden: boolean): void {
    if (this.disposed) return;
    if (this.hidden && !hidden) this.quickAgain();
    this.hidden = hidden;
    if (this.hiddenTimer !== null) {
      this.fx.clearTimer(this.hiddenTimer);
      this.hiddenTimer = null;
    }
    if (!hidden) return;
    this.hiddenTimer = this.fx.setTimer(() => {
      this.hiddenTimer = null;
      this.release();
    }, HIDDEN_RELEASE_MS);
  }

  /**
   * The terminal left the screen, or is back on it. Parking gives up a
   * reconnect that is waiting; coming back only lifts the refusals: the caller
   * kicks to resume.
   */
  setParked(parked: boolean): void {
    if (this.disposed || this.parked === parked) return;
    this.parked = parked;
    this.coming = false;
    if (!parked) {
      this.quickAgain();
      if (this.parkSent && this.phase === "live") this.socket?.send(encodeUnpark());
      this.parkSent = false;
      return;
    }
    // A probe that times out reconnects: not for a terminal nobody looks at.
    this.clearProbe();
    if (this.phase === "reconnecting") this.release();
    else this.sendPark();
  }

  /**
   * A parked terminal is about to be shown: a tap that stopped sending goes on now, not
   * when the page has changed. `false`: it was not shown after all, so silence again.
   * Only for a live connection that was asked to be silent; any other stays as it is.
   */
  setComing(coming: boolean): void {
    if (this.disposed || !this.parked) return;
    if (coming) {
      if (this.phase !== "live" || this.socket === null || !this.parkCapable) return;
      this.coming = true;
      if (!this.parkSent) return;
      this.parkSent = false;
      this.socket.send(encodeUnpark());
      return;
    }
    if (!this.coming) return;
    this.coming = false;
    this.clearProbe();
    // A seed on its way is let in first (`seedArrived`).
    if (!this.seeding) this.sendPark();
  }

  private sendPark(): void {
    if (this.phase !== "live" || this.socket === null || !this.parkCapable || this.parkSent) return;
    this.parkSent = true;
    this.socket.send(encodePark());
  }

  /** Parked over a live socket that carries nothing: the tap stopped sending. */
  isQuiet(): boolean {
    return this.parkSent && this.phase === "live";
  }

  /**
   * Fetch the older lines a seed left out: a new full join, whose seed replaces what the terminal
   * holds. Nothing happens when none are missing, or while the stream is not live.
   */
  loadHistory(): void {
    if (this.disposed || this.history !== "short" || this.phase !== "live") return;
    // Nothing applied: a full join is under way. If it asked for everything it brings them.
    const coming = this.applied === 0 && this.wantsWhole;
    this.wantsWhole = true;
    this.setHistory("loading");
    if (!coming) this.rejoinFull();
  }

  /** The program cleared its history: the older lines are gone at the tap too, so nothing is missing. */
  historyCleared(): void {
    if (this.history !== "short") return;
    this.wantsWhole = true;
    this.setHistory("whole");
  }

  private setHistory(history: HistoryState): void {
    if (this.history === history) return;
    this.history = history;
    this.cb.onHistory?.(history);
  }

  /** Give the socket back and keep the position: the next kick resumes from it. */
  release(): void {
    if (this.disposed || this.isSettled() || this.phase === "sleeping" || this.phase === "expired") return;
    this.socketGen += 1;
    this.clearAllTimers();
    if (this.mintAbort) {
      this.mintAbort.abort();
      this.mintAbort = null;
    }
    const s = this.socket;
    this.socket = null;
    this.seeding = false;
    this.coming = false;
    this.phase = "sleeping";
    this.reconnectReason = null;
    this.emit();
    if (s) s.close(1000);
  }

  /** Unmount: close 1000, cancel timers, mint no further tickets. */
  dispose(): void {
    this.disposed = true;
    if (this.hiddenTimer !== null) {
      this.fx.clearTimer(this.hiddenTimer);
      this.hiddenTimer = null;
    }
    // Bump the generation so in-flight frames on the old socket are
    // ignored by the gen-guarded handlers after dispose.
    this.socketGen += 1;
    this.clearAllTimers();
    if (this.mintAbort) {
      this.mintAbort.abort();
      this.mintAbort = null;
    }
    const s = this.socket;
    this.socket = null;
    // Nothing queued reaches the sink any more (the batch in flight is the last).
    this.writeQueue.length = 0;
    this.queuedBytes = 0;
    if (s) s.close(1000);
  }

  /**
   * Send one keystroke payload. Returns false (and does not queue)
   * when the stream is not live or parked — the caller drops it with a
   * transient caption. A large paste goes as several frames, in order and at once.
   * Binary (xterm `onBinary`) bytes are UTF-8
   * decoded to the pinned string frame. `held`: it was typed while the terminal
   * was still shown and had to wait for input before it, so parking does not
   * refuse it.
   */
  sendInput(data: string | Uint8Array, held = false): boolean {
    if (this.phase !== "live" || this.socket === null || this.disposed || (this.parked && !held)) {
      this.cb.onTransient?.("input dropped (not live)");
      return false;
    }
    if (typeof data === "string") for (const piece of inputPieces(data)) this.socket.send(encodeInput(piece));
    else this.socket.send(encodeBinaryInput(data));
    this.typedGen = this.socketGen;
    this.typedAt = this.fx.now();
    return true;
  }

  /**
   * Whether the input sent here has reached the program, for a request that must
   * come after it: null when nothing is in doubt, or an older tap cannot say. It
   * costs one ping, because the runner types what came before a ping before it
   * passes the ping on. False: the connection does not answer or is gone, so the
   * last keys may be lost. Who asks while an earlier question is open (an Esc that
   * passes an Enter) gets the same answer.
   */
  typedArrived(): Promise<boolean> | null {
    const gen = this.typedGen;
    if (gen === null) return this.arriving;
    this.typedGen = null;
    if (this.phase !== "live" || this.socket === null || gen !== this.socketGen) {
      return this.fx.now() - this.typedAt > TYPED_DOUBT_MS ? null : Promise.resolve(false);
    }
    if (!this.pongCapable) return null;
    this.ping(this.socket);
    const nth = this.pingsSent;
    const arriving = new Promise<boolean>((resolve) => {
      let late: unknown = null;
      const waited = {
        nth,
        heard: (): void => {
          this.fx.clearTimer(late);
          this.pongAwaited = null;
          resolve(true);
        },
      };
      this.pongAwaited = waited;
      const arm = (): void => {
        const since = this.fx.now();
        late = this.fx.setTimer(() => {
          // The pong can stand behind a long screen that is still coming in.
          if (this.pongAwaited === waited && this.lastHeardAt > since) {
            arm();
            return;
          }
          if (this.pongAwaited === waited) this.pongAwaited = null;
          resolve(false);
        }, PROBE_TIMEOUT_MS);
      };
      arm();
    });
    this.arriving = arriving;
    void arriving.then(() => {
      if (this.arriving === arriving) this.arriving = null;
    });
    return arriving;
  }

  /** Discard stream position and rejoin FULL (used when the Profile grid changes). */
  rejoinFull(): void {
    if (this.disposed || this.isSettled()) return;
    this.applied = 0;
    // Asleep or expired: the full join happens at the wake (applied is already 0).
    if (this.phase === "sleeping" || this.phase === "expired") return;
    this.clearAllTimers();
    // Bump the generation so the old socket's close handler is ignored
    // (it must not schedule a competing reconnect after rejoin).
    this.socketGen += 1;
    const s = this.socket;
    this.socket = null;
    if (s) s.close(1000);
    this.phase = "connecting";
    void this.connect();
  }

  // ------------------------------------------------------------ connect

  private async connect(): Promise<void> {
    if (this.disposed || this.isSettled()) return;
    const from = this.epoch !== null && this.applied > 0 ? this.applied : undefined;
    const abort = new AbortController();
    this.mintAbort = abort;
    this.lastTryAt = this.fx.now();
    let ticket: string;
    try {
      const result = await this.fx.mintTicket(this.termId, abort.signal);
      ticket = result.ticket;
    } catch (e) {
      this.mintAbort = null;
      if (this.disposed || this.isInert()) return;
      if (e instanceof TermsApiError) {
        // The edge auth lapsed (a login redirect, a 401, or a 403 that is not
        // kb's own problem+json): settle quietly until a kick re-mints.
        if (e.status === 401 || (e.status === 403 && e.type === null)) return this.expire();
        if (e.status === 404) {
          // A bodiless 404 is the disabled gate; a problem+json
          // `terminal-not-found` means the terminal itself is gone.
          if (e.type !== null && e.type.endsWith("terminal-not-found")) {
            // Gone after it was live: it ended while we were away. Keep the
            // transcript for reading; "blocked" is for disabled / not permitted.
            return this.everLive ? this.endGone() : this.block("terminal not found");
          }
          return this.block("terminal disabled");
        }
        if (e.status === 403) return this.block("not permitted");
      }
      // Any other failure (incl. 429 ticket-table-full) is retryable. A
      // TypeError from fetch is the browser being offline.
      this.reconnectReason = e instanceof TypeError ? "offline" : null;
      this.scheduleReconnect();
      return;
    }
    this.mintAbort = null;
    if (this.disposed || this.isInert()) return;
    const inflate = this.inflateBroken ? undefined : this.fx.inflate;
    const url = wsUrl(
      this.termId,
      ticket,
      from,
      from !== undefined ? (this.epoch ?? undefined) : undefined,
      from !== undefined ? this.mseq : undefined,
      this.profile,
      inflate !== undefined,
      this.wantsWhole ? undefined : SHORT_HISTORY,
      this.run,
    );
    const gen = ++this.socketGen;
    // A seed cut short by the previous socket must not swallow this
    // connection's data frames as seed payload.
    this.seeding = false;
    this.heardThisSocket = false;
    this.pongCapable = false;
    this.pingsSent = 0;
    this.pongsHeard = 0;
    this.pongAwaited = null;
    this.parkCapable = false;
    this.parkSent = false;
    this.coming = false;
    this.clearProbe();
    const handlers: SocketHandlers = {
      onMessageBinary: (frame) => {
        if (gen === this.socketGen) this.onBinary(frame);
      },
      onMessageText: (text) => {
        if (gen === this.socketGen) this.onText(text);
      },
      onClose: (code, reason) => {
        if (gen === this.socketGen) this.onClose(code, reason ?? "");
      },
    };
    this.socket = this.fx.openSocket(
      url,
      inflate === undefined ? handlers : inOrder(handlers, inflate, () => {
        this.inflateBroken = true;
      }),
    );
    this.armWatchdog(gen);
    this.emit();
  }

  private scheduleReconnect(): void {
    if (this.disposed || this.isInert()) return;
    // Nobody looks at it: it stays without a connection until it is shown (a
    // server restart would otherwise bring every kept terminal back at once).
    if (this.parked) {
      this.release();
      return;
    }
    this.phase = "reconnecting";
    this.clearWatchdog();
    this.clearLiveReset();
    this.armReconnect(this.delay());
    this.emit();
  }

  private delay(): number {
    const random = (): number => this.fx.random();
    // Nobody looks at the page.
    if (this.hidden) return nextDelay(this.attempt, random);
    const now = this.fx.now();
    this.cutAt ??= now;
    if (now - this.cutAt >= QUICK_MS) this.slowTries += 1;
    return nextDelay(this.attempt, random, Math.min(MAX_BACKOFF_MS, QUICK_MAX_BACKOFF_MS * 2 ** this.slowTries));
  }

  /** QUICK_MS counts from the next failure on: it was live, or it is back on screen (the time away is no wait of the reader's). */
  private quickAgain(): void {
    this.cutAt = null;
    this.slowTries = 0;
  }

  private armReconnect(ms: number): void {
    this.clearReconnect();
    this.nextTryAt = this.fx.now() + ms;
    this.reconnectTimer = this.fx.setTimer(() => this.tryNow(), ms);
    this.armCountdown();
  }

  /** The caption says how long is left: say it again when that is a second less. */
  private armCountdown(): void {
    const left = this.nextTryAt - this.fx.now();
    if (left <= 1000 || this.hidden) return;
    this.countTimer = this.fx.setTimer(() => {
      this.countTimer = null;
      this.emit();
      this.armCountdown();
    }, left - (Math.ceil(left / 1000) - 1) * 1000);
  }

  private clearReconnect(): void {
    if (this.reconnectTimer !== null) this.fx.clearTimer(this.reconnectTimer);
    this.reconnectTimer = null;
    if (this.countTimer !== null) this.fx.clearTimer(this.countTimer);
    this.countTimer = null;
  }

  /** Ended/blocked phases never reconnect. Read through a method so the
  *  `connect()` resume check after `await mintTicket` does not compare
  *  against a narrowed union (TS2367). */
  private isSettled(): boolean {
    return this.phase === "ended" || this.phase === "blocked";
  }

  /** Settled, or released/expired: nothing may schedule a connect on its own. */
  private isInert(): boolean {
    return this.isSettled() || this.phase === "sleeping" || this.phase === "expired";
  }

  /** The edge session lapsed: stop, no timers, wait for a kick. */
  private expire(): void {
    this.phase = "expired";
    this.socketGen += 1;
    this.clearAllTimers();
    const s = this.socket;
    this.socket = null;
    if (s) s.close(1000);
    this.emit();
  }

  /** The terminal ended while we were away (mint 404 after live): keep the transcript. */
  private endGone(): void {
    this.phase = "ended";
    this.endedGone = true;
    this.socketGen += 1;
    this.clearAllTimers();
    const s = this.socket;
    this.socket = null;
    if (s) s.close(1000);
    this.emit();
  }

  /** Terminal-side block (pin/width mismatch): stop permanently, no retry. */
  block(reason: string): void {
    this.phase = "blocked";
    this.blockedReason = reason;
    this.socketGen += 1;
    this.clearAllTimers();
    if (this.mintAbort) {
      this.mintAbort.abort();
      this.mintAbort = null;
    }
    const s = this.socket;
    this.socket = null;
    if (s) s.close(1000);
    this.emit();
  }

  private onClose(code: number, reason: string): void {
    this.socket = null;
    if (this.disposed || this.isInert()) return;
    // 1012 (server restart) and every other unexpected close take the
    // same bounded backoff. The socket-generated watchdog going off
    // closes through here too (see armWatchdog).
    this.noteClose(code, reason);
    this.scheduleReconnect();
  }

  /**
   * Record why the socket went away: the relay's distinct close reasons
   * (idle / slow consumer / service restart) name the caption, and a close
   * before ANY frame arrived (a refused upgrade shows up as a bare 1006) counts
   * toward the "cannot reach terminal" caption.
   */
  private noteClose(code: number, reason: string): void {
    // Only the relay's own `idle` reason is captioned idle: a bare 1001 (going
    // away, no reason) is a plain reconnect.
    this.reconnectReason = reason === "idle" ? "idle"
      : reason === "slow consumer" || code === 1013 ? "slow link"
      : reason === "service restart" || code === 1012 ? "service restarting"
      : null;
    this.preHelloFails = this.heardThisSocket ? 0 : this.preHelloFails + 1;
  }

  /** Close the live socket for a gap/protocol full rejoin. */
  private closeForRejoin(): void {
    this.socketGen += 1;
    this.clearWatchdog();
    const s = this.socket;
    this.socket = null;
    if (s) s.close(1000);
  }

  // ------------------------------------------------------------ frames

  private armWatchdog(gen: number): void {
    this.clearWatchdog();
    this.watchdog = this.fx.setTimer(() => {
      this.watchdog = null;
      if (this.disposed || gen !== this.socketGen || this.socket === null) return;
      if (this.isSettled()) return;
      // No first frame within the watchdog budget of open: treat as a
      // dead connection and rejoin (resume from `applied` when known).
      this.preHelloFails += 1;
      this.reconnectReason = null;
      this.closeForRejoin();
      this.scheduleReconnect();
    }, FIRST_FRAME_WATCHDOG_MS);
  }

  private clearWatchdog(): void {
    if (this.watchdog !== null) {
      this.fx.clearTimer(this.watchdog);
      this.watchdog = null;
    }
  }

  private clearLiveReset(): void {
    if (this.liveResetTimer !== null) {
      this.fx.clearTimer(this.liveResetTimer);
      this.liveResetTimer = null;
    }
  }

  private clearProbe(): void {
    if (this.probeTimer !== null) {
      this.fx.clearTimer(this.probeTimer);
      this.probeTimer = null;
    }
  }

  /** Every frame on the current socket proves it alive: note it, cancel an open probe. */
  private heard(): void {
    this.lastHeardAt = this.fx.now();
    this.heardThisSocket = true;
    this.clearProbe();
  }

  private clearAllTimers(): void {
    this.awaitDrain = false;
    this.clearProbe();
    this.clearWatchdog();
    this.clearLiveReset();
    this.clearReconnect();
  }

  private markLive(): void {
    this.clearWatchdog();
    const wasLive = this.phase === "live";
    this.phase = "live";
    this.everLive = true;
    this.reconnectReason = null;
    if (wasLive) {
      // Already live on this generation: keep the original 5s timer.
      // Re-arming on every frame would postpone the attempt reset
      // indefinitely under steady traffic.
      this.emit();
      return;
    }
    this.clearLiveReset();
    // A link that comes and goes is quick again after each cut.
    this.quickAgain();
    const gen = this.socketGen;
    // `attempt` resets only after the connection stayed live ≥ 5 s.
    this.liveResetTimer = this.fx.setTimer(() => {
      this.liveResetTimer = null;
      if (this.phase === "live" && gen === this.socketGen) this.attempt = 0;
    }, LIVE_BEFORE_RESET_MS);
    this.emit();
  }

  /**
   * Queue one item: payload bytes, or a step that runs after every write queued
   * before it has completed. An idle queue starts draining in a microtask, never
   * inside the frame handler.
   */
  private enqueue(item: QueueItem): void {
    this.writeQueue.push(item);
    if (typeof item !== "function") this.queuedBytes += item.length;
    if (this.draining) return;
    this.draining = true;
    queueMicrotask(() => this.drain());
  }

  /**
   * Run the queue until it is empty or a batch is in flight (its completion
   * resumes here). Called only while `draining` is held. A sink throw is
   * swallowed, in a step or a write, so it cannot poison what is queued behind
   * it: the stream machine stays alive.
   */
  private drain(): void {
    const q = this.writeQueue;
    for (;;) {
      if (this.disposed) q.length = 0;
      if (q.length === 0) {
        this.draining = false;
        return;
      }
      const head = q[0];
      if (typeof head === "function") {
        q.shift();
        try {
          head();
        } catch {
          // Swallowed (see above).
        }
        continue;
      }
      // The payloads up to the next step or the bound are one batch.
      let n = 1;
      let bytes = head.length;
      while (n < q.length && n < WRITE_BATCH_MAX_PAYLOADS) {
        const next = q[n];
        if (typeof next === "function" || bytes + next.length > WRITE_BATCH_MAX_BYTES) break;
        bytes += next.length;
        n += 1;
      }
      const batch = q.splice(0, n) as Uint8Array[];
      this.queuedBytes -= bytes;
      if (this.awaitDrain && this.queuedBytes <= QUEUE_RESUME_BYTES) {
        this.awaitDrain = false;
        void this.connect();
      }
      let issuing = true;
      let completed = false;
      const done = (): void => {
        if (completed) return;
        completed = true;
        // A completion inside the sink call continues the loop below; a later
        // one resumes in a microtask, outside the sink's own parse loop.
        if (!issuing) queueMicrotask(() => this.drain());
      };
      const last = n - 1;
      for (let i = 0; i < n; i += 1) {
        try {
          this.sink.write(batch[i], i === last ? done : noop);
        } catch {
          if (i === last) done();
        }
      }
      issuing = false;
      if (!completed) return;
    }
  }

  /**
   * More is waiting than the terminal can parse in reasonable time. Close, keep
   * what is queued, and resume from the end of it when `drain` has caught up
   * (parked or hidden: when somebody looks again).
   */
  private shedLoad(): void {
    if (this.parked || this.hidden) {
      this.release();
      return;
    }
    this.clearAllTimers();
    this.closeForRejoin();
    this.phase = "reconnecting";
    this.reconnectReason = "catching up";
    this.awaitDrain = true;
  }

  private enqueueReset(): void { this.enqueue(() => this.sink.reset()); }

  private enqueueResize(cols: number, rows: number): void {
    this.enqueue(() => this.sink.resize(cols, rows));
  }

  private onBinary(frame: Uint8Array): void {
    if (this.disposed || this.isSettled()) return;
    this.heard();
    let decoded: { offset: number; payload: Uint8Array };
    try {
      decoded = decodeBinaryFrame(frame);
    } catch (e) {
      if (e instanceof WireProtocolError) {
        this.gaps += 1;
        this.applied = 0;
        this.closeForRejoin();
        this.scheduleReconnect();
      }
      return;
    }
    const { offset, payload } = decoded;
    if (this.seeding) {
      if (payload.length > this.seedLen - this.seedWritten) {
        // Straddle: a chunk running past the declared seed length.
        this.seeding = false;
        this.gaps += 1;
        this.applied = 0;
        this.closeForRejoin();
        this.scheduleReconnect();
        return;
      }
      this.enqueue(payload);
      this.seedWritten += payload.length;
      if (this.seedWritten >= this.seedLen) this.seedArrived();
    } else if (offset === this.applied) {
      this.enqueue(payload);
      this.applied += payload.length;
      this.markLive();
    } else if (offset < this.applied) {
      const overlap = Math.min(this.applied - offset, payload.length);
      if (overlap < payload.length) {
        this.enqueue(payload.subarray(overlap));
        this.applied += payload.length - overlap;
      }
      this.markLive();
    } else {
      // off > applied: GAP — close and rejoin FULL (no `from`).
      this.gaps += 1;
      this.applied = 0;
      this.closeForRejoin();
      this.scheduleReconnect();
      return;
    }
    // Not in the middle of a seed: there is no offset to resume from yet.
    if (!this.seeding && this.queuedBytes > QUEUE_MAX_BYTES) this.shedLoad();
    this.emit();
  }

  /** The whole seed is queued: live bytes go on from its offset. */
  private seedArrived(): void {
    this.seeding = false;
    this.applied = this.seedOffset;
    const partial = this.seedPartial;
    if (!partial) this.wantsWhole = true;
    // Behind the seed's bytes: the reader has the older lines only once they are parsed, and output
    // of before the seed that is still queued may clear a history this seed brings back.
    this.enqueue(() => {
      this.cb.onSeeded?.();
      this.setHistory(partial ? "short" : "whole");
    });
    this.markLive();
    // The silence that waited for the end of this seed (`setComing`). Asked for already in every other case.
    if (this.parked && !this.coming) this.sendPark();
  }

  /** A marker from before the seed was taken: its effect is on the terminal already. */
  private isRepeat(offset: number): boolean {
    return Number.isSafeInteger(offset) && offset < this.seedOffset;
  }

  private onText(text: string): void {
    if (this.disposed || this.isSettled()) return;
    this.heard();
    let frame: ServerTextFrame;
    try {
      frame = parseTextFrame(text);
    } catch {
      // Malformed server text: ignore (never thrown to the term).
      return;
    }
    switch (frame.t) {
      case "hello": {
        if (this.epoch !== null && frame.epoch !== this.epoch) {
          // Epoch changed: discard the held offset; the next connect
          // omits `from` (full join). The server sends a seed on this
          // connection when the epoch is stale, so we keep reading.
          this.applied = 0;
          this.mseq = 0;
          this.seedOffset = 0;
        }
        this.epoch = frame.epoch;
        this.pongCapable = frame.pong === true;
        this.parkCapable = frame.park === true;
        this.preHelloFails = 0;
        this.cb.onViewer?.(typeof frame.viewer === "string" ? frame.viewer : null);
        // The tap marks the viewer live before writing hello, and a
        // resume of an idle terminal is answered with hello alone.
        this.markLive();
        // Nothing applied (fresh connect, stale epoch, gap, cut seed): this
        // connection is a FULL join and its seed re-announces every picture.
        if (this.applied === 0) this.cb.onFullJoin?.();
        if (this.parked) this.sendPark();
        break;
      }
      case "profile":
        if (
          Number.isSafeInteger(frame.cols) && Number.isSafeInteger(frame.rows) &&
          Number.isSafeInteger(frame.scrollback) &&
          frame.cols >= 1 && frame.cols <= 1000 && frame.rows >= 1 && frame.rows <= 1000 &&
          frame.scrollback >= 0 && frame.scrollback <= 1_000_000
        ) {
          this.cb.onProfile?.(frame);
        }
        break;
      case "imagedef":
        this.noteMarkerSeq(frame.seq);
        this.cb.onImageDef?.(frame);
        break;
      case "seed": {
        // Validate (unsafe/negative leaks into ?from=); an invalid seed is
        // ignored and must not poison the write queue.
        if (!Number.isSafeInteger(frame.offset) || !Number.isSafeInteger(frame.len) ||
          frame.offset < 0 || frame.len < 0 || frame.offset > Number.MAX_SAFE_INTEGER) {
          break;
        }
        this.enqueueReset();
        if (frame.mseq !== undefined) this.noteMarkerSeq(frame.mseq);
        this.seedPartial = frame.partial === true;
        // The terminal was just reset: until the seed payload is fully
        // written nothing is applied, so a socket lost mid-seed
        // rejoins FULL instead of resuming from a stale offset.
        this.applied = 0;
        this.seeding = true;
        this.seedOffset = frame.offset;
        this.seedLen = frame.len;
        this.seedWritten = 0;
        this.resets += 1;
        this.clearWatchdog();
        if (frame.len === 0) this.seedArrived();
        break;
      }
      case "resize":
        this.noteMarkerSeq(frame.seq);
        if (
          !this.isRepeat(frame.offset) &&
          Number.isSafeInteger(frame.cols) && Number.isSafeInteger(frame.rows) &&
          frame.cols >= 1 && frame.cols <= 1000 &&
          frame.rows >= 1 && frame.rows <= 1000
        ) {
          this.enqueueResize(frame.cols, frame.rows);
        }
        break;
      case "sizechanged":
        this.noteMarkerSeq(frame.seq);
        if (!this.isRepeat(frame.offset)) this.cb.onSizeChanged?.(frame.cols, frame.rows, frame.by);
        break;
      case "gfxreset":
        this.noteMarkerSeq(frame.seq);
        this.cb.onGfxReset?.(frame.gen);
        break;
      case "clipboard":
        this.cb.onClipboard?.(frame.data_b64);
        break;
      case "error":
        break;
      case "pong":
        // heard() already cancelled the probe.
        this.pongsHeard += 1;
        if (this.pongAwaited !== null && this.pongsHeard >= this.pongAwaited.nth) this.pongAwaited.heard();
        break;
      case "exit": {
        // Remaining data up to `offset` is already queued ahead of this
        // frame (in-order delivery); end permanently, never reconnect.
        this.phase = "ended";
        this.exitCode = frame.code;
        this.socketGen += 1;
        this.clearAllTimers();
        const s = this.socket;
        this.socket = null;
        if (s) s.close(1000);
        break;
      }
      case "unknown":
      default:
        break;
    }
    this.emit();
  }

  /**
   * Remember the newest marker sequence applied so a resume tells the tap
   * which markers it still owes (it replays only `seq > mseq`). Join-time
   * defs carry seq 0 and never lower it; an unsafe value is ignored so it
   * cannot poison the next `?mseq=`.
   */
  private noteMarkerSeq(seq: number): void {
    if (Number.isSafeInteger(seq) && seq > this.mseq) this.mseq = seq;
  }

  private emit(): void {
    this.cb.onState(this.getState());
    // Nothing brings the older lines any more, or not before the reader has signed in again.
    if (this.history === "loading" && (this.isSettled() || this.phase === "expired")) this.setHistory("short");
  }
}
