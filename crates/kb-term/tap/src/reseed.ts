// kb-term tap: the reseed (A/B capture) recipe with mode restore. Pure
// orchestration over a ControlLike and a Twin.
//
// Why: whenever the tap lost bytes (pause, restart), the twin is rebuilt
// from tmux itself. The recipe (spike T6: 12/12 identical reconstructions,
// 10/10 concurrent, and after a >300 s disconnect) is: wait for a quiescent
// point, then in ONE stdin write capture the pane twice around a
// `capture-pane`, retry if output interleaves, feed the capture to the twin,
// restore modes, then feed every %output that arrived after B, in order,
// with no gap. Live %output during a reseed is queued here; the caller must
// not feed the twin meanwhile.
//
// The capture is joined with CRLF and NOT sliced by history_size+cursor_y:
// with `-J` wrapped rows are joined, so the capture has fewer lines than
// grid rows whenever any line wrapped. The twin re-wraps at the same width;
// the twin's total line count is compared to B.history_size + rows, blank
// tail rows are padded with CRLFs, and an overflow counts a discard and
// retries from statement 2.
//
// The same recipe can build a second twin (`ReseedOpts.twin`) beside the live
// one. That is how the tap finds output tmux dropped when a pane closed:
// `sameScreen` compares the two and `catchUpBytes` takes a receiver of the
// stream from the live twin's screen to the captured one.

import type { Twin } from './twin.ts';
import { PANE_ID_RE } from './control.ts';

/** The narrow surface reseed needs from the control client. */
export interface ControlLike {
  cmd(line: string): Promise<string[]>;
  write(lines: string[]): Promise<string[]>[];
  onOutput(cb: (pane: string, bytes: Uint8Array, ageMs?: number) => void): void;
}

/** Quiet window before a capture is safe. STARTING value, unmeasured. */
export const QUIESCENT_MS = 50;
/** Absolute bound on the quiescent wait; then proceed with quiescent:false. */
export const QUIESCENT_MAX_MS = 2000;
export const MAX_RESEED_ATTEMPTS = 5;

/**
 * Mode format names queried in the same write as the capture. Confirmed on
 * tmux 3.7c by term_int_mode_formats_exist_on_pinned_tmux (display-message
 * -a); a name missing there would be dropped from this list and the restore.
 */
export const MODE_FORMATS = [
  'alternate_on',
  'scroll_region_upper',
  'scroll_region_lower',
  'wrap_flag',
  'cursor_flag',
  'insert_flag',
  'keypad_cursor_flag',
  'keypad_flag',
  'origin_flag',
] as const;

/**
 * Mode flags the seed needs to put a joining viewer back in the pane's input
 * state (FSR2): the mouse tracking set and encoding and bracketed paste. (tmux
 * 3.7c has no focus-reporting format, so ?1004 is not restored by a reseed; a
 * seed taken from a live twin still carries it.) Queried after the base formats and each value is sent as
 * `x#{name}` so a name this tmux does not know leaves a bare `x` token
 * instead of a missing one (which would shift every later field). Confirmed
 * on tmux 3.7c by term_int_mode_formats_exist_on_pinned_tmux. A reply
 * without them (an older shape) parses as unknown and restores nothing.
 */
export const EXTRA_MODE_FORMATS = [
  'mouse_standard_flag',
  'mouse_button_flag',
  'mouse_all_flag',
  'mouse_sgr_flag',
  'bracket_paste_flag',
] as const;

const ESC = '\x1b';
/** Synchronized-frame end: the parser is back in ground state after this. */
const FRAME_END = `${ESC}[?2026l`;
const FRAME_END_BYTES = new TextEncoder().encode(FRAME_END);

export interface ModeState {
  alternateOn: boolean;
  scrollTop: number | null;
  scrollBottom: number | null;
  wrap: boolean | null;
  cursor: boolean | null;
  insert: boolean | null;
  keypadCursor: boolean | null;
  keypad: boolean | null;
  origin: boolean | null;
  /** Mouse reporting the pane's app enabled: 1000 / 1002 / 1003 (null =
   * the reply did not carry the field). */
  mouseStandard: boolean | null;
  mouseButton: boolean | null;
  mouseAll: boolean | null;
  /** SGR mouse encoding (1006). */
  mouseSgr: boolean | null;
  bracketPaste: boolean | null;
}

export interface ReseededResult {
  attempts: number;
  quiescent: boolean;
  bytesFed: number;
  historySize: number;
  mode: ModeState | null;
  a: ReseedMarker;
  b: ReseedMarker;
  /** The -a (alternate-screen) capture rejected, but the reseed proceeded
   * (non-alt pane). Observable so a broken -a capture is not invisible. */
  altUnsupported: boolean;
}

/** One attempt: what it fed, or why it cannot stand. */
type AttemptResult =
  | { ok: Omit<ReseededResult, 'attempts' | 'quiescent'>; reason?: undefined }
  | { ok?: undefined; reason: string };

export interface ReseedStats {
  totalAttempts: number;
  reseedCalls: number;
  preABytes: number;
  interleavedRetries: number;
  abDisagreeRetries: number;
  badMarkerRetries: number;
  badModeRetries: number;
  overflowRetries: number;
  givesUp: number;
  queuedDroppedBytes: number;
  altUnsupported: number;
  quiescentFalse: number;
}

export interface ReseedOpts {
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
  quiescentMs?: number;
  quiescentMaxMs?: number;
  maxAttempts?: number;
  onReseeded?: (r: ReseededResult) => void;
  /** Called when a capture is complete, once per attempt: the output seen so
   * far is in it (output during the capture itself fails the attempt). */
  onCaptured?: () => void;
  /**
   * Feed the post-B queued bytes to the twin after the mode restore
   * (default true: the standalone T5 behaviour). createTapStack sets
   * false: the TapServer's own twin chain is the single feeder and feeds
   * the same bytes (post-withhold, through the ring) once the pause ends,
   * so feeding the queued raw bytes as well would double-feed the twin
   * and reintroduce withheld bytes.
   */
  feedQueued?: boolean;
  /** `reseed` only: the twin to rebuild instead of the constructor's. */
  twin?: Twin;
  /** `reseed` only: how many scrollback lines to capture (default: all). */
  history?: number;
}

export class ReseedError extends Error {
  readonly attempts: number;
  readonly reason: string;
  constructor(reason: string, attempts: number) {
    super(`reseed gave up after ${attempts} attempts: ${reason}`);
    this.name = 'ReseedError';
    this.attempts = attempts;
    this.reason = reason;
  }
}

/** A/B capture markers: tmux's own `#{history_size} #{cursor_x} #{cursor_y}`. */
export interface ReseedMarker {
  history: number;
  cursorX: number;
  cursorY: number;
}

function parseMarker(lines: string[] | undefined, tag: string): ReseedMarker | null {
  if (!lines || lines.length === 0) return null;
  const parts = lines[0].split(/\s+/).filter((x) => x.length > 0);
  if (parts.length < 4 || parts[0] !== tag) return null;
  const history = Number(parts[1]);
  const cursorX = Number(parts[2]);
  const cursorY = Number(parts[3]);
  if (![history, cursorX, cursorY].every(Number.isInteger) || history < 0) return null;
  return { history, cursorX, cursorY };
}

function parseMode(lines: string[] | undefined): ModeState | null {
  if (!lines || lines.length === 0) return null;
  const parts = lines[0].split(/\s+/);
  if (parts.length === 0 || parts[0] !== 'M') return null;
  const num = (i: number): number | null => {
    const v = Number(parts[i]);
    return Number.isInteger(v) ? v : null;
  };
  const flag = (i: number): boolean | null => {
    const t = parts[i];
    if (t === '1') return true;
    if (t === '0') return false;
    return null;
  };
  // Optional tail (EXTRA_MODE_FORMATS), each token `x<0|1>`.
  const extra = (i: number): boolean | null => {
    const t = parts[i];
    if (t === 'x1') return true;
    if (t === 'x0') return false;
    return null;
  };
  return {
    alternateOn: parts[1] === '1',
    scrollTop: num(2),
    scrollBottom: num(3),
    wrap: flag(4),
    cursor: flag(5),
    insert: flag(6),
    keypadCursor: flag(7),
    keypad: flag(8),
    origin: flag(9),
    mouseStandard: extra(10),
    mouseButton: extra(11),
    mouseAll: extra(12),
    mouseSgr: extra(13),
    bracketPaste: extra(14),
  };
}

/** Render a command rejection for a reason string: keep ControlError
 * `.lines` (the %error reply lines) alongside the message, which alone
 * discards tmux's diagnosis. */
function errorText(err: unknown): string {
  const base = err instanceof Error ? err.message : String(err);
  const lines = (err as { lines?: unknown } | null)?.lines;
  if (Array.isArray(lines) && lines.length > 0) return `${base}: ${lines.join('; ')}`;
  return base;
}

/** Offending-line diagnostics for a parse failure: 'empty', or the first
 * line truncated so a giant capture line cannot bloat the reason. */
function describeLines(lines: string[] | undefined): string {
  if (!lines || lines.length === 0) return 'empty';
  const first = lines[0];
  return JSON.stringify(first.length > 120 ? `${first.slice(0, 120)}…` : first);
}

/** A mode line is malformed when parseMode could not extract a complete
 * state from it (wrong tag, non-numeric fields, partial flags). An empty
 * reply is missing, not malformed. */
function modeMalformed(lines: string[] | undefined, mode: ModeState | null): boolean {
  if (mode === null) return lines !== undefined && lines.length > 0;
  // The alternate-screen token is parsed leniently (alternateOn is a plain
  // boolean); a present-but-garbage token must still retry like the others.
  const alt = lines?.[0]?.split(/\s+/)[1];
  if (alt !== '0' && alt !== '1') return true;
  return (
    [mode.scrollTop, mode.scrollBottom, mode.wrap, mode.cursor, mode.insert,
      mode.keypadCursor, mode.keypad, mode.origin].some((v) => v === null)
  );
}

/** Mode restore bytes: DECSTBM, origin, other modes, then an absolute CUP
 * LAST (CSI r homes the cursor; with origin mode the row is relative to the
 * region top). tmux's scroll_region_upper/lower are 0-BASED: for a full
 * 30-row pane tmux reports (0, 29), so DECSTBM -- which is 1-based -- needs
 * +1 on both fields. CI run 42433387483 proved both halves of that: the
 * reseeded twin's scrollBottom was 28 (the raw 29 written as a 1-based
 * bottom) while a byte-faithful reference twin had 29. A full-window region
 * (0..rows-1) is deliberately NOT emitted: it is exactly the twin's default
 * scroll region and the round-trip only corrupts state.
 *
 * Under origin mode (DECOM), tmux's cursor_y is still the viewport-absolute
 * 0-based row, but the emitted CUP row is region-relative, so the restore
 * subtracts the region top (scrollTop) and clamps to row 1 (a cursor whose
 * row was outside the region homes to the region top under CUP); with
 * origin off the emitted row stays the absolute cursorY+1. */
export function modeRestoreBytes(mode: ModeState | null, cursorX: number, cursorY: number, rows: number): string {
  let s = '';
  let cupRow = cursorY + 1; // 1-based absolute row (tmux cursor_y is 0-based)
  if (mode) {
    const top = mode.scrollTop;
    const bottom = mode.scrollBottom;
    if (
      top !== null &&
      bottom !== null &&
      top <= bottom &&
      !(top === 0 && bottom === rows - 1)
    ) {
      s += `${ESC}[${top + 1};${bottom + 1}r`;
      if (mode.origin === true) cupRow = Math.max(1, cursorY - top + 1);
    }
    if (mode.origin !== null) s += `${ESC}[?6${mode.origin ? 'h' : 'l'}`;
    if (mode.wrap !== null) s += `${ESC}[?7${mode.wrap ? 'h' : 'l'}`;
    if (mode.cursor !== null) s += `${ESC}[?25${mode.cursor ? 'h' : 'l'}`;
    if (mode.insert !== null) s += `${ESC}[4${mode.insert ? 'h' : 'l'}`;
    if (mode.keypadCursor !== null) s += `${ESC}[?1${mode.keypadCursor ? 'h' : 'l'}`;
    if (mode.keypad !== null) s += mode.keypad ? `${ESC}=` : `${ESC}>`;
  }
  s += `${ESC}[${cupRow};${cursorX + 1}H`;
  return s;
}

/**
 * Input-mode restore bytes (FSR2), fed to the twin AFTER the capture so the
 * twin's seed carries the pane's real input state: bracketed paste
 * on either buffer, and the mouse tracking set + SGR encoding ONLY
 * while the alternate screen is active. A main-screen pane never gets mouse
 * modes (the withholder strips them live and the seed strips them on a main
 * seed; a mouse mode left on after an app exit would eat the wheel). Fields
 * the reply did not carry restore nothing.
 */
export function inputModeRestoreBytes(mode: ModeState | null): string {
  if (!mode) return '';
  let s = '';
  if (mode.bracketPaste === true) s += `${ESC}[?2004h`;
  if (mode.alternateOn) {
    if (mode.mouseStandard === true) s += `${ESC}[?1000h`;
    if (mode.mouseButton === true) s += `${ESC}[?1002h`;
    if (mode.mouseAll === true) s += `${ESC}[?1003h`;
    if (mode.mouseSgr === true) s += `${ESC}[?1006h`;
  }
  return s;
}

function joinLines(lines: string[]): string {
  return lines.map((l) => (l.endsWith('\r') ? l.slice(0, -1) : l)).join('\r\n');
}

function countIn(haystack: Uint8Array, needle: Uint8Array): boolean {
  outer: for (let i = 0; i + needle.length <= haystack.length; i++) {
    for (let j = 0; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) continue outer;
    }
    return true;
  }
  return false;
}

interface QuiescentState {
  lastOutputAt: number;
  frameEnded: boolean;
  /** When `?2026l` was last seen: a frame end counts as quiescent only if
   * fresh (at/after the wait start), not a stale tail survivor. */
  frameEndedAt: number;
  tail: Uint8Array;
}

export class Reseeder {
  private readonly control: ControlLike;
  private readonly twin: Twin;
  private readonly now: () => number;

  private readonly feedQueued: boolean;
  private readonly sleep: (ms: number) => Promise<void>;
  private readonly qstates = new Map<string, QuiescentState>();
  private readonly st: ReseedStats = {
    totalAttempts: 0,
    reseedCalls: 0,
    preABytes: 0,
    interleavedRetries: 0,
    abDisagreeRetries: 0,
    badMarkerRetries: 0,
    badModeRetries: 0,
    overflowRetries: 0,
    givesUp: 0,
    queuedDroppedBytes: 0,
    altUnsupported: 0,
    quiescentFalse: 0,
  };
  private active: {
    pane: string;
    queue: Uint8Array[];
    interleaved: boolean;
    aResolved: boolean;
    bResolved: boolean;
    closed: boolean;
  } | null = null;

  constructor(control: ControlLike, twin: Twin, opts?: ReseedOpts) {
    this.control = control;
    this.twin = twin;
    this.feedQueued = opts?.feedQueued ?? true;
    // Monotonic clock: only elapsed time matters here, and a wall-clock
    // backward step must not outlive a deadline.
    this.now = opts?.now ?? (() => performance.now());
    this.sleep = opts?.sleep ?? ((ms: number) => new Promise<void>((r) => setTimeout(r, ms)));
    control.onOutput((pane, bytes) => this.noteOutput(bytes, pane));
  }

  /** Track the post-transform stream for the quiescent wait; queue output
   * arriving during a reseed. Called by the control subscription (and
   * directly by tests). */
  noteOutput(bytes: Uint8Array, pane = ''): void {
    const q = this.qstate(pane);
    q.lastOutputAt = this.now();
    const grown = new Uint8Array(Math.min(q.tail.length + bytes.length, 128));
    grown.set(q.tail.subarray(0, Math.max(0, grown.length - bytes.length)));
    grown.set(bytes.subarray(Math.max(0, bytes.length - grown.length)), Math.max(0, grown.length - bytes.length));
    q.tail = grown;
    const frameNow = countIn(q.tail, FRAME_END_BYTES);
    if (frameNow && !q.frameEnded) {
      // Rising edge only: fresh bytes that merely follow a frame end must
      // not re-stamp it, or every later wait reads as instantly quiescent.
      q.frameEndedAt = this.now();
    }
    q.frameEnded = frameNow;
    const a = this.active;
    if (a && (pane === '' || pane === a.pane)) {
      if (a.closed) {
        // The reseed slot is closed: the normal pipeline feeds the twin
        // now; nothing is queued (and nothing is silently counted away).
      } else if (!a.aResolved) {
        // already inside the capture: drop silently, but count it.
        this.st.preABytes += bytes.length;
      } else if (!a.bResolved) {
        // between A's %begin and B's %end: this attempt cannot stand.
        a.interleaved = true;
      } else {
        // after B's %end: feed after the mode restore, with no gap.
        const copy = new Uint8Array(bytes.length);
        copy.set(bytes);
        a.queue.push(copy);
      }
    }
  }

  stats(): ReseedStats {
    return { ...this.st };
  }

  private qstate(pane: string): QuiescentState {
    let q = this.qstates.get(pane);
    if (!q) {
      q = { lastOutputAt: -Infinity, frameEnded: false, frameEndedAt: -Infinity, tail: new Uint8Array(0) };
      this.qstates.set(pane, q);
    }
    return q;
  }

  async waitQuiescent(pane: string, opts?: ReseedOpts): Promise<boolean> {
    // Per-call now/sleep win over the constructor's (tests inject a fake
    // clock here); ignoring them froze the wait forever.
    const now = opts?.now ?? this.now;
    const sleepFn = opts?.sleep ?? this.sleep;
    const qms = opts?.quiescentMs ?? QUIESCENT_MS;
    if (qms <= 0) return true;
    const max = opts?.quiescentMaxMs ?? QUIESCENT_MAX_MS;
    const q = this.qstate(pane);
    const start = now();
    for (;;) {
      const t = now();
      // A `?2026l` seen at/after this wait started that is ALSO the most
      // recent output proves the parser is back in ground state; a stale
      // one (in particular a frame end that landed BEFORE this wait
      // started, even within the previous qms) or one superseded by
      // fresh output falls through to the silence rule instead. There is
      // deliberately no start-qms grace window: a producer that ended
      // its burst milliseconds before reseed() must earn quiescence by
      // the silence rule, not by a frame end it already had.
      if (q.frameEndedAt >= start && q.frameEndedAt >= q.lastOutputAt) return true;
      if (t - q.lastOutputAt >= qms) return true;
      if (t - start >= max) return false;
      await sleepFn(Math.max(1, Math.min(5, qms)));
    }
  }

  async reseed(paneId: string, opts?: ReseedOpts): Promise<ReseededResult> {
    // paneId is spliced into tmux command lines verbatim: only tmux's own
    // `%N` form is accepted, anything else is rejected before any write.
    if (!PANE_ID_RE.test(paneId)) throw new ReseedError(`invalid pane id ${JSON.stringify(paneId)}`, 0);
    const maxAttempts = opts?.maxAttempts ?? MAX_RESEED_ATTEMPTS;
    this.st.reseedCalls++;
    const quiescent = await this.waitQuiescent(paneId, opts);
    if (!quiescent) this.st.quiescentFalse++;
    let lastReason = 'no attempt';
    for (let attempt = 1; attempt <= maxAttempts; attempt++) {
      this.st.totalAttempts++;
      const active = { pane: paneId, queue: [] as Uint8Array[], interleaved: false, aResolved: false, bResolved: false, closed: false };
      this.active = active;
      try {
        const result = await this.attempt(paneId, active, opts);
        if (result.ok) {
          const out: ReseededResult = { attempts: attempt, quiescent, ...result.ok };
          opts?.onReseeded?.(out);
          return out;
        }
        lastReason = result.reason;
      } catch (err) {
        // Preserve ControlError.lines (%error reply lines): the message
        // alone discards tmux's diagnosis.
        lastReason = errorText(err);
      } finally {
        this.active = null;
        // Only count bytes as "dropped" when we owned feeding them
        // (feedQueued false: the caller's chain feeds them, so they are
        // not dropped at all).
        if (this.feedQueued) this.st.queuedDroppedBytes += active.queue.reduce((n, b) => n + b.length, 0);
      }
    }
    this.st.givesUp++;
    throw new ReseedError(lastReason, maxAttempts);
  }
  private async attempt(
    pane: string,
    active: { pane: string; queue: Uint8Array[]; interleaved: boolean; aResolved: boolean; bResolved: boolean; closed: boolean },
    opts?: ReseedOpts,
  ): Promise<AttemptResult> {
    const twin = opts?.twin ?? this.twin;
    const from = `-${opts?.history ?? ''}`;
    const aCmd = `display-message -p -t ${pane} 'A #{history_size} #{cursor_x} #{cursor_y}'`;
    const capture = `capture-pane -p -e -J -S ${from} -t ${pane}`;
    const altCapture = `capture-pane -p -e -J -S ${from} -a -t ${pane}`;
    const bCmd = `display-message -p -t ${pane} 'B #{history_size} #{cursor_x} #{cursor_y}'`;
    const modeCmd = `display-message -p -t ${pane} 'M ${MODE_FORMATS.map((f) => `#{${f}}`).join(' ')} ${EXTRA_MODE_FORMATS.map((f) => `x#{${f}}`).join(' ')}'`;
    const ps = this.control.write([aCmd, capture, altCapture, bCmd, modeCmd]);
    ps[0].then(
      () => {
        active.aResolved = true;
      },
      () => {
        active.aResolved = true;
      },
    );
    ps[3].then(
      () => {
        active.bResolved = true;
        opts?.onCaptured?.();
      },
      () => {
        active.bResolved = true;
      },
    );
    // the -a capture must not abort a non-alt reseed if this tmux lacks it,
    // but its rejection is retained (with the %error lines) so an alt
    // reseed reports the real diagnosis, not an invented reason.
    let altError: unknown = null;
    const altPromise: Promise<string[] | null> = ps[2].then(
      (lines) => lines,
      (err: unknown) => {
        this.st.altUnsupported++;
        altError = err;
        return null;
      },
    );
    const [aLines, captureLines, altLines, bLines, modeLines] = await Promise.all([
      ps[0],
      ps[1],
      altPromise,
      ps[3],
      ps[4],
    ]);
    if (active.interleaved) {
      this.st.interleavedRetries++;
      return { reason: 'output interleaved between A and B' };
    }
    const a = parseMarker(aLines, 'A');
    const b = parseMarker(bLines, 'B');
    if (!a || !b) {
      this.st.badMarkerRetries++;
      // Carry the offending line (or 'empty') so a gives-up is diagnosable.
      const which = !a ? 'A' : 'B';
      return { reason: `unparseable ${which} marker: ${describeLines(!a ? aLines : bLines)}` };
    }
    if (a.history !== b.history || a.cursorX !== b.cursorX || a.cursorY !== b.cursorY) {
      this.st.abDisagreeRetries++;
      return { reason: 'A and B disagree' };
    }
    const mode = parseMode(modeLines);
    if (modeMalformed(modeLines, mode)) {
      // Malformed-but-present mode line: retry like a bad marker.
      this.st.badModeRetries++;
      return { reason: `unparseable mode line: ${describeLines(modeLines)}` };
    }
    if (mode === null) {
      // Empty reply: no evidence to retry on; counted (never thrown away
      // silently) and the restore proceeds CUP-only.
      this.st.badModeRetries++;
    }
    let bytesFed = 0;
    const feed = async (text: string): Promise<void> => {
      bytesFed += new TextEncoder().encode(text).length;
      await twin.feed(text);
    };
    const feedBytes = async (bytes: Uint8Array): Promise<void> => {
      bytesFed += bytes.length;
      await twin.feed(bytes);
    };
    const padTo = async (which: 'normal' | 'alt', expected: number): Promise<boolean> => {
      let n = twin.lineCount(which);
      if (n > expected) return false;
      if (n === expected) return true;
      // Blank-tail padding must append from the bottom row: CRLFs fed with
      // the cursor mid-screen only move the cursor down and never add a
      // line, so park it on the last row first. Each LF at the bottom then
      // scrolls exactly one blank row into the buffer.
      await feed(`${ESC}[${twin.rows};1H`);
      n = twin.lineCount(which);
      if (n > expected) return false;
      while (n < expected) {
        const before = n;
        await feed('\r\n'.repeat(Math.min(1024, expected - n)));
        n = twin.lineCount(which);
        if (n === before) return n === expected; // no progress (scrollback cap)
      }
      return n === expected;
    };
    twin.reset();
    const normalLines = Math.min(b.history, opts?.history ?? b.history) + twin.rows;
    const captured = joinLines(captureLines);
    // `-e` spells line drawing as SO ... SI around the DEC letters, so G1
    // must be the DEC graphics set while the capture is parsed.
    const lineDrawing = captured.includes('\x0e') || (altLines ?? []).some((l) => l.includes('\x0e'));
    if (lineDrawing) await feed(`${ESC})0`);
    if (mode?.alternateOn) {
      if (altLines === null) {
        return { reason: `alternate screen on but -a capture failed: ${errorText(altError)}` };
      }
      if (normalLines > twin.rows) {
        // `-a` captures only the hidden screen; the history precedes the
        // alternate screen in the other capture. Once that is fed, the
        // history is above the screen, which makes room for the hidden one.
        await feed(`${captured}${lineDrawing ? '\x0f' : ''}${ESC}[m${ESC}[H${ESC}[J`);
      }
      await feed(joinLines(altLines));
      if (!(await padTo('normal', normalLines))) {
        this.st.overflowRetries++;
        return { reason: 'normal-buffer line count overflow' };
      }
      if (lineDrawing) await feed('\x0f'); // each capture starts outside SO
      // The switch keeps the cursor where the normal screen left it.
      await feed(`${ESC}[?1049h${ESC}[H`);
      await feed(joinLines(captureLines.slice(-twin.rows)));
      if (!(await padTo('alt', twin.rows))) {
        this.st.overflowRetries++;
        return { reason: 'alt-buffer line count overflow' };
      }
    } else {
      await feed(captured);
      if (!(await padTo('normal', normalLines))) {
        this.st.overflowRetries++;
        return { reason: 'normal-buffer line count overflow' };
      }
    }
    if (lineDrawing) await feed(`\x0f${ESC})B`);
    await feed(modeRestoreBytes(mode, b.cursorX, b.cursorY, twin.rows));
    const inputModes = inputModeRestoreBytes(mode);
    if (inputModes !== '') await feed(inputModes);
    // Drain until the queue is empty, then close the slot in the same
    // synchronous turn: per spec §3 step 5, every %output after B's %end
    // is fed, in order, with no gap. A single for-of durably loses bytes
    // that land after its final length check (they were counted as
    // queuedDroppedBytes by the finally in reseed()), which makes the
    // emitted-reference comparison unwinnable under live flow. The
    // final empty check and the close have no await between them, so no
    // %output can land in the queue after the check: JS code runs
    // atomically between awaits. Anything arriving after the close is
    // post-reseed stream and feeds the twin via the normal pipeline.
    // With feedQueued false the caller (TapServer's twin chain) is the
    // single feeder: the queued raw bytes are left un-fed (the ring
    // already holds their post-withhold form), so the twin is fed exactly
    // once and never sees withheld bytes.
    while (this.feedQueued && active.queue.length > 0) {
      const batch = active.queue.splice(0, active.queue.length);
      for (const chunk of batch) await feedBytes(chunk);
    }
    active.closed = true;
    return { ok: { bytesFed, historySize: b.history, mode, a, b, altUnsupported: altLines === null } };
  }
}

/** The public xterm buffer API these helpers read. */
interface ScreenBuffer {
  active: {
    type: 'normal' | 'alternate';
    baseY: number;
    getLine(i: number): { translateToString(trimRight: boolean): string } | undefined;
  };
}

const activeBuffer = (twin: Twin): ScreenBuffer['active'] => (twin.term.buffer as ScreenBuffer).active;

/** Whether the twin shows the alternate screen. */
export function onAltScreen(twin: Twin): boolean {
  return activeBuffer(twin).type === 'alternate';
}

/** The scrollback, in screens, that `sameScreen` reads above the screen. */
export const COMPARED_SCREENS = 3;

/** The text of the screen and of `above` lines before it, without the
 * whitespace. */
function endText(twin: Twin, above: number): string {
  const buf = activeBuffer(twin);
  let text = '';
  for (let i = Math.max(0, buf.baseY - above); i < buf.baseY + twin.rows; i++) text += buf.getLine(i)?.translateToString(true) ?? '';
  return text.replace(/\s+/g, '');
}

/** Whether two twins show the same screen: the same buffer, with text that
 * ends the same. After a resize tmux and xterm wrap the cursor's line
 * differently, so one screen can start further up in the same text: each
 * screen must be the end of the other twin's text. Colours, blanks and the
 * cursor do not count: a capture spells them differently from the program. */
export function sameScreen(a: Twin, b: Twin): boolean {
  if (onAltScreen(a) !== onAltScreen(b)) return false;
  const [screenA, screenB] = [endText(a, 0), endText(b, 0)];
  if (screenA === screenB) return true;
  if (screenA === '' || screenB === '') return false;
  return endText(a, COMPARED_SCREENS * a.rows).endsWith(screenB) && endText(b, COMPARED_SCREENS * b.rows).endsWith(screenA);
}

/** Most scrollback lines one catch-up sends. The tap drops a viewer that is
 * 8 MiB behind the stream, so a catch-up must stay well below that. */
export const CATCH_UP_LINES = 10_000;

/** Stream bytes that take a receiver to the screen of `to`: leave the
 * program's modes and the alternate screen, clear the screen, then print the
 * last `scrollback` history lines of `to` (the ones the receiver has not
 * scrolled past yet) and its screen. The receiver keeps its own scrollback.
 * CAN first, because the stream can end inside a sequence; one synchronized
 * frame, so nothing half drawn shows. The soft reset (`CSI ! p`) ends such a
 * frame in xterm, so it goes ahead of it; the scroll region and the pen are
 * per screen, so they follow the switch. */
export function catchUpBytes(to: Twin, scrollback: number): Uint8Array {
  return new TextEncoder().encode(
    `\x18${ESC}[!p${ESC}[?2026h${ESC}[?1049l${ESC}[?1000;1002;1003;1004;1005;1006;1015;1016;2004l` +
      `${ESC}[r${ESC}[m${ESC}[?7h${ESC}[H${ESC}[J${to.serialize.serialize({ scrollback })}${FRAME_END}`,
  );
}

/** One-shot convenience for tests that do not need a persistent reseeder. */
export async function reseed(control: ControlLike, twin: Twin, paneId: string, opts?: ReseedOpts): Promise<ReseededResult> {
  return new Reseeder(control, twin, opts).reseed(paneId, opts);
}
