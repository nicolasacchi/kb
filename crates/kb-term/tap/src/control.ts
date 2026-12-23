// kb-term tap: tmux control-mode client. Zero workspace dependencies.
//
// Spawns `tmux -C attach -f ignore-size` (never PATH tmux: the binary comes
// from config/KB_TMUX_BIN) and decodes tmux control mode with T3's
// ControlDecoder; this module adds connection management on top:
//
//  * right after the attach acknowledgement, `refresh-client -f pause-after=20`
//    (PAUSE_AFTER_SECS) bounds the backlog a stalled tap can make tmux hold;
//  * right after pause-after, when `paneId` is configured,
//    `refresh-client -r '<pane>:<OSC 10/11 colour report>'` twice (fixed kb
//    theme) so a pane's OSC 10/11 query is answered with the theme colours
//    even when the tap is the first attached client (tmux answers from the
//    first client, whose colours are zeroed; orchestrator addition);
//  * command correlation: each command line written gets one
//    `%begin <time> <num> <flags>` ... `%end|%error <time> <num> <flags>`
//    block (only flags-bit-1 blocks answer our commands; others are
//    skipped); lines in the block are raw replies (split on \n only, by the
//    decoder); `cmd` rejects with the %error text; `write` sends several
//    commands in ONE stdin write and returns their promises (reseed needs
//    the A/capture/B batch to be written atomically);
//  * %pause: `refresh-client -A '%P:continue'` is written immediately (pane
//    argument QUOTED -- the unquoted form fails with a %error parse) BEFORE
//    the onPause callback runs, so a reseed triggered by onPause always
//    writes its A/B commands after the continue;
//  * program end: `remain-on-exit on` keeps a dead pane and its session, so
//    tmux sends no `%exit` when the program ends. A session subscription
//    (`refresh-client -B`, PANES_SUBSCRIPTION) reports every pane's dead
//    flag and exit status, and `onProgram` hears each report;
//  * lost client: a control process that ends, or closes its pipe, without a
//    `%exit` (a SIGKILL) reaches `onExit` with the reason CLIENT_GONE,
//    unless `stop` ended it.
//
// The tap-process wiring (what a dead program, a gone session and a lost
// client mean to the viewers) lives in main.ts; this module only exposes
// the events.
// Security boundary: the tmux control socket is an unauthenticated
// local-trust pipe -- any local process that can reach the socket path can
// run tmux commands through this client. Permissions/ownership of the
// socket are the tmux owner's responsibility (runner.sock / tap.sock are
// 0600, owned by the runner/tap user; the socket registry is a later unit;
// T5 receives the path from config and spawns tmux itself). Within this
// module the only boundary is structural: pane tokens are tmux's `%N` form
// before splicing, and no client string is ever written into an argv
// unvalidated.

import { ControlDecoder, type CtlEvent } from './decode.ts';

/** Stall policy: tmux drops output paused longer than this. */
export const PAUSE_AFTER_SECS = 20;

/** Fixed kb theme colours (the anchor's first client is a control client
 * only after a runner restart; tmux answers a pane's OSC 10/11 from the
 * first attached client, whose colours are zeroed, so the tap reports the
 * theme itself -- orchestrator addition, T7). Values mirror the T9
 * responder defaults (`#d4d4d4` foreground / `#1e1e1e` background). */
export const THEME_FG = '#d4d4d4';
export const THEME_BG = '#1e1e1e';

/** `#RRGGBB` -> X11 `rgb:RRRR/GGGG/BBBB` (each byte doubled, 16 bits per
 * channel) -- the string tmux's `colour_parseX11` accepts. */
function hex16(hex: string): string {
  const h = hex.replace(/^#/, '');
  const pair = (s: string): string => `${s}${s}`;
  return `${pair(h.slice(0, 2))}/${pair(h.slice(2, 4))}/${pair(h.slice(4, 6))}`;
}

/** The exact `refresh-client -r` commands that report the fixed theme
 * colours for `pane` (OSC 10 foreground + OSC 11 background, BEL-terminated
 * replies as `tty_keys_colours` parses them). Pinned byte-for-byte by tests;
 * callers must pass a `PANE_ID_RE`-validated pane id. */
export function colourReportCommands(pane: string, fg: string = THEME_FG, bg: string = THEME_BG): string[] {
  const esc = String.fromCharCode(27);
  const bel = String.fromCharCode(7);
  return [
    `refresh-client -r '${pane}:${esc}]10;rgb:${hex16(fg)}${bel}'`,
    `refresh-client -r '${pane}:${esc}]11;rgb:${hex16(bg)}${bel}'`,
  ];
}

/** Pane ids are tmux's own `%N` tokens; anything else is rejected before it
 * can be spliced into a command line (injection via paneId). */
export const PANE_ID_RE = /^%\d+$/;

/** Exact wire form for the pause continue (pane QUOTED). Pinned by tests. */
export function continueCommand(pane: string): string {
  if (!PANE_ID_RE.test(pane)) throw new Error(`invalid pane id ${JSON.stringify(pane)}`);
  return `refresh-client -A '${pane}:continue'`;
}
/** Exact wire form for pausing a pane explicitly (pane QUOTED, same
 * convention as the continue). Used by the term-int pause test to trigger
 * the documented per-pane pause deterministically. */
export function pauseCommand(pane: string): string {
  if (!PANE_ID_RE.test(pane)) throw new Error(`invalid pane id ${JSON.stringify(pane)}`);
  return `refresh-client -A '${pane}:pause'`;
}

/** Name of the pane-state subscription, echoed in each of its reports. */
const PANES_SUB = 'kb-panes';

/** The pane-state subscription. Its target is empty (the attached session):
 * tmux skips a dead pane in a pane subscription, so `%N` as the target never
 * reports a death. The format walks every pane of every window and gives one
 * `<pane> <dead> <status>;` entry each. tmux compares the value about once a
 * second and sends it only when it changed, plus once after the subscribe. */
export const PANES_SUBSCRIPTION = `refresh-client -B '${PANES_SUB}::#{W:#{P:#{pane_id} #{pane_dead} #{pane_dead_status};}}'`;

/** The `onExit` reason for a control process that ended without `%exit`. */
export const CLIENT_GONE = 'control process ended without %exit';

/** Whether the terminal's program runs. `code` is null when tmux knows no
 * exit status: a signal ended the program. `pane` is the dead pane, or null
 * when the session has several. */
export type ProgramState = { dead: false } | { dead: true; code: number | null; pane: string | null };

/** The program state in a PANES_SUBSCRIPTION report, or null for any other
 * line or a malformed one. One live pane keeps the terminal alive. When all
 * are dead the code is that of the lowest pane id, the pane the terminal was
 * launched with. */
export function parseProgramState(line: string): ProgramState | null {
  if (!line.startsWith(`%subscription-changed ${PANES_SUB} `)) return null;
  const sep = line.indexOf(' : ');
  if (sep < 0) return null;
  const entries = [...line.slice(sep + 3).matchAll(/%(\d{1,9}) ([01]) (\d{0,3});/g)];
  // Every byte of the value must belong to an entry.
  if (entries.length === 0 || entries.reduce((n, e) => n + e[0].length, sep + 3) !== line.length) return null;
  if (entries.some((e) => e[2] === '0')) return { dead: false };
  const first = entries.reduce((a, b) => (Number(b[1]) < Number(a[1]) ? b : a));
  return { dead: true, code: first[3] === '' ? null : Number(first[3]), pane: entries.length === 1 ? `%${first[1]}` : null };
}

/** Exact argv for the control attach. Production never influences size. */
export function attachArgv(tmuxBin: string, socketPath: string, sessionName: string): string[] {
  // argv is an array (no shell), so injection is structural, not textual;
  // still reject the empty/NUL cases that could never name a sane target.
  for (const [what, v] of [['tmuxBin', tmuxBin], ['socketPath', socketPath], ['sessionName', sessionName]] as const) {
    if (v.length === 0 || v.includes('\0')) throw new Error(`invalid ${what} for control attach`);
  }
  return [tmuxBin, '-S', socketPath, '-C', 'attach', '-f', 'ignore-size', '-t', sessionName];
}

/** What a spawned process must provide; Bun.Subprocess satisfies this. */
export interface SpawnedProcess {
  stdin: { write(data: string): unknown };
  stdout: AsyncIterable<Uint8Array>;
  kill(): void;
}

export type SpawnFn = (argv: string[]) => SpawnedProcess;

const textDecoder = new TextDecoder('utf-8');

interface BunProc {
  stdin: { write(d: string): unknown };
  stdout: AsyncIterable<Uint8Array>;
  kill(): void;
}

interface BunHost {
  Bun: { spawn(a: string[], o: unknown): BunProc };
}

function defaultSpawn(argv: string[]): SpawnedProcess {
  const host = globalThis as unknown as BunHost;
  const proc = host.Bun.spawn(argv, { stdin: 'pipe', stdout: 'pipe', stderr: 'ignore' });
  return {
    stdin: { write: (d: string) => proc.stdin.write(d) },
    stdout: proc.stdout,
    kill: () => proc.kill(),
  };
}

export type OutputHandler = (pane: string, bytes: Uint8Array, ageMs?: number) => void;
export type PaneHandler = (pane: string) => void;
export type ExitHandler = (reason: string) => void;

/** A window grid size in cells. */
export interface GridSize {
  cols: number;
  rows: number;
}
export type LayoutHandler = (grid: GridSize) => void;
export type ProgramHandler = (state: ProgramState) => void;

/** Largest grid dimension the tap accepts (the same bound as its own
 * `--cols`/`--rows` arguments). */
const MAX_GRID_DIM = 1000;

function gridFrom(cols: number, rows: number): GridSize | null {
  if (!Number.isSafeInteger(cols) || !Number.isSafeInteger(rows)) return null;
  if (cols < 1 || cols > MAX_GRID_DIM || rows < 1 || rows > MAX_GRID_DIM) return null;
  return { cols, rows };
}

/** The window size named by a `%layout-change` notification line, or null
 * for any other line or a malformed one. The visible layout (4th token) wins
 * over the full layout (3rd) so a zoomed window reports what is shown; both
 * start `<checksum>,<cols>x<rows>,`. */
export function parseLayoutChange(line: string): GridSize | null {
  if (!line.startsWith('%layout-change ')) return null;
  const tokens = line.split(' ');
  const layout = tokens[3] ?? tokens[2];
  if (layout === undefined) return null;
  const m = /^[0-9a-f]+,(\d{1,4})x(\d{1,4})(?:,|$)/.exec(layout);
  if (m === null) return null;
  return gridFrom(Number(m[1]), Number(m[2]));
}

/** The grid size in a `display-message -p '#{window_width} #{window_height}'`
 * reply line, or null. */
export function parseGridReply(line: string): GridSize | null {
  const m = /^(\d{1,4}) (\d{1,4})$/.exec(line.trim());
  if (m === null) return null;
  return gridFrom(Number(m[1]), Number(m[2]));
}

/** The pane tmux reports as current, whether it is on the alternate screen,
 * and whether it is `blank`: on the main screen with no text and no history,
 * as a pane is before its program printed. */
export interface PaneState {
  pane: string;
  alt: boolean;
  blank: boolean;
}

/** Parse `%3 1 40` (`#{pane_id} #{alternate_on} #{history_size}`) and the
 * lines of the screen into a PaneState; null for any other first line. */
export function parsePaneStateReply(line: string, screen: string[]): PaneState | null {
  const m = /^(%\d{1,9}) ([01]) (\d{1,9})$/.exec(line.trim());
  if (m === null) return null;
  const alt = m[2] === '1';
  return { pane: m[1], alt, blank: !alt && Number(m[3]) === 0 && screen.every((l) => l.trim() === '') };
}

interface Pending {
  replies: string[];
  resolve: (lines: string[]) => void;
  reject: (err: Error) => void;
}

export class ControlError extends Error {
  readonly lines: string[];
  constructor(text: string, lines: string[]) {
    super(text.length > 0 ? text : 'tmux control command failed');
    this.name = 'ControlError';
    this.lines = lines;
  }
}

export interface ControlDeps {
  tmuxBin: string;
  socketPath: string;
  sessionName: string;
  spawn?: SpawnFn;
  /** Override for the pause-after seconds sent on attach (default 20). */
  pauseAfterSecs?: number;
  /** The tap's pane id (`%N`, validated against PANE_ID_RE): when set, the
   * fixed theme colours are reported with `refresh-client -r` right after
   * the pause-after line (orchestrator addition). */
  paneId?: string;
}

export class Control {
  private readonly deps: ControlDeps;
  private readonly dec = new ControlDecoder();
  private proc: SpawnedProcess | null = null;
  private readonly pending: Pending[] = [];
  private readonly byNum = new Map<string, Pending>();
  private currentNum: string | null = null;
  private readonly outHandlers: OutputHandler[] = [];
  private readonly pauseHandlers: PaneHandler[] = [];
  private readonly continueHandlers: PaneHandler[] = [];
  private readonly exitHandlers: ExitHandler[] = [];
  private readonly layoutHandlers: LayoutHandler[] = [];
  private readonly programHandlers: ProgramHandler[] = [];
  private started = false;
  /** A `%exit` was dispatched: the end of the process is explained. */
  private exitSeen = false;
  private held = false;
  private resumeWait: (() => void) | null = null;
  /** Most recent read/dispatch failure. Recorded and surfaced here instead
   * of silently ending handling (one bad event must not kill the client). */
  lastError: Error | null = null;
  /** The exact reason the attach-time pause-after command failed, if it
   * did (a %error or exit). Kept so stall failures are diagnosable; null
   * means the command was accepted. */
  lastPauseAfterError: string | null = null;
  constructor(deps: ControlDeps) {
    this.deps = deps;
  }

  onOutput(cb: OutputHandler): void {
    this.outHandlers.push(cb);
  }
  onPause(cb: PaneHandler): void {
    this.pauseHandlers.push(cb);
  }
  onContinue(cb: PaneHandler): void {
    this.continueHandlers.push(cb);
  }
  onExit(cb: ExitHandler): void {
    this.exitHandlers.push(cb);
  }
  /** Called with the new window size on every `%layout-change`. */
  onLayout(cb: LayoutHandler): void {
    this.layoutHandlers.push(cb);
  }
  /** Called with every report of the pane-state subscription: the state at
   * attach, then each change. The same state can be reported twice. */
  onProgram(cb: ProgramHandler): void {
    this.programHandlers.push(cb);
  }

  /** Ask tmux for the current window size (one `display-message`; no
   * client string reaches the command line). Null when the reply is not a
   * size. */
  async queryGrid(): Promise<GridSize | null> {
    const lines = await this.cmd("display-message -p '#{window_width} #{window_height}'");
    return parseGridReply(lines[0] ?? '');
  }

  /** Ask tmux for the current pane's PaneState (no client string reaches the
   * command line). Null when the reply is not that shape. */
  async queryPaneState(): Promise<PaneState | null> {
    const [state, screen] = await Promise.all(this.write(["display-message -p '#{pane_id} #{alternate_on} #{history_size}'", 'capture-pane -p']));
    return parsePaneStateReply(state[0] ?? '', screen);
  }

  /** Spawn the control attach and write `refresh-client -f pause-after=20`
   * immediately. Control mode emits `%begin`/`%end` only for client-issued
   * commands, NOT for the attach itself, so there is no attach ack to wait
   * for: start() resolves when the pause-after Pending resolves (its own
   * `%end`). tmux does emit a flags-0 block for the attach (observed on
   * 3.7c); dispatch ignores every block without the client flag, so it can
   * never be paired with a Pending. Resolves once the
   * pause-after block has closed, or throws after a 10s deadline. */
  async start(): Promise<void> {
    const spawn = this.deps.spawn ?? defaultSpawn;
    this.proc = spawn(attachArgv(this.deps.tmuxBin, this.deps.socketPath, this.deps.sessionName));
    this.started = true;
    void this.readLoop(this.proc);
    const { promise: ackPromise, resolve: ack } = Promise.withResolvers<void>();
    const attachLines = [`refresh-client -f pause-after=${this.deps.pauseAfterSecs ?? PAUSE_AFTER_SECS}`];
    if (this.deps.paneId !== undefined) {
      // A pane id spliced into a `refresh-client -r` argument is an injection
      // vector; reject anything that is not tmux's `%N` form before writing.
      if (!PANE_ID_RE.test(this.deps.paneId)) {
        throw new Error(`invalid pane id: ${this.deps.paneId}`);
      }
      attachLines.push(...colourReportCommands(this.deps.paneId));
    }
    attachLines.push(PANES_SUBSCRIPTION);
    const acks = this.write(attachLines);
    const [pauseAck] = acks;
    // A tmux without subscriptions refuses the line (kept in lastError); the
    // tap then learns of an end from `%exit` alone.
    acks[acks.length - 1].catch((err: unknown) => {
      this.lastError = err instanceof Error ? err : new Error(String(err));
    });
    // Resolved or rejected (`%error`): the line is on the wire either way.
    // A rejection is recorded (not swallowed silently) so a stall after a
    // failed pause-after is diagnosable; it surfaces through the RSS lane
    // if at all.
    pauseAck.then(() => ack(), (err: unknown) => {
      this.lastPauseAfterError = err instanceof Error ? err.message : String(err);
      ack();
    });
    let timer: ReturnType<typeof setTimeout> | null = null;
    const deadline = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => reject(new Error('control attach timed out after 10s')), 10_000);
    });
    try {
      await Promise.race([ackPromise, deadline]);
    } finally {
      clearTimeout(timer);
    }
  }

  /** Hold/resume the read loop. The integration driver stalls the tap with
   * SIGSTOP now (a userspace hold does not stop Bun's stream from
   * prefetching the pipe, so tmux never saw the stall -- CI run
   * 42430279772); this remains a shutdown helper: stop() clears any hold
   * before killing the process. */
  setHeld(held: boolean): void {
    this.held = held;
    if (!held && this.resumeWait) {
      const r = this.resumeWait;
      this.resumeWait = null;
      r();
    }
  }

  cmd(line: string): Promise<string[]> {
    return this.write([line])[0];
  }

  /** Send several commands in ONE stdin write; returns one promise per line,
   * in order. Each promise resolves with the block's raw reply lines
   * (trailing \r stripped) or rejects with the %error text. Never throws
   * synchronously: a not-started (or failing) write returns rejected
   * promises, so `.catch()` callers see the failure, and pendings pushed
   * by this call are never orphaned on a %begin block that never comes. */
  write(lines: string[]): Promise<string[]>[] {
    if (!this.proc) {
      const err = new Error('control client not started');
      return lines.map(() => Promise.reject<string[]>(err));
    }
    const promises: Promise<string[]>[] = [];
    const pendings: Pending[] = [];
    for (const _line of lines) {
      const { promise, resolve, reject } = Promise.withResolvers<string[]>();
      const pend: Pending = { replies: [], resolve, reject };
      this.pending.push(pend);
      pendings.push(pend);
      promises.push(promise);
    }
    try {
      this.writeRaw(lines.join('\n'));
    } catch (err) {
      // stdin failed synchronously AFTER pendings were pushed: pop exactly
      // the ones this call created and reject them, so none is orphaned.
      this.pending.splice(this.pending.length - pendings.length, pendings.length);
      const e = err instanceof Error ? err : new Error(String(err));
      for (const pend of pendings) pend.reject(e);
      return promises;
    }
    return promises;
  }

  /** Send one command through write() (so it owns its Pending and its
   * %begin/%end block is consumed correctly) but drop the promise: used for
   * the pause continue, whose reply no caller awaits. */
  private writeFireAndForget(text: string): void {
    const [p] = this.write([text]);
    // No caller awaits this promise; the rejection goes to lastError so a
    // broken stdin pipe is diagnosable instead of silent. (write() never
    // throws synchronously, so the dispatch try/catch around this call does
    // not fire -- the rejection here is the failure the %pause hook records.)
    p.catch((err: unknown) => {
      this.lastError = err instanceof Error ? err : new Error(String(err));
    });
  }

  stop(): void {
    this.setHeld(false);
    this.proc?.kill();
    this.proc = null;
  }

  private writeRaw(text: string): void {
    if (!this.proc) throw new Error('control client not started');
    this.proc.stdin.write(text.endsWith('\n') ? text : `${text}\n`);
  }

  private async readLoop(proc: SpawnedProcess): Promise<void> {
    try {
      const it = proc.stdout[Symbol.asyncIterator]();
      for (;;) {
        if (this.held) {
          const { promise, resolve } = Promise.withResolvers<void>();
          this.resumeWait = resolve;
          await promise;
          if (!this.started) return;
        }
        const next = await it.next();
        if (next.done) break;
        for (const ev of this.dec.push(next.value)) {
          try {
            this.dispatch(ev);
          } catch (err) {
            // One bad event must not kill the client: record it and keep
            // handling instead of silently ending the loop.
            this.lastError = err instanceof Error ? err : new Error(String(err));
          }
          // One read can hold a reply and the output that came after it. Let
          // the reply's waiter run first: a reseed takes the position of its
          // capture there, and output that came later is not in the capture.
          if (ev.kind === 'end' || ev.kind === 'error') await Promise.resolve();
        }
      }
    } catch (err) {
      this.lastError = err instanceof Error ? err : new Error(String(err));
    } finally {
      // tmux died mid-reseed: every blocked cmd/write promise must reject
      // instead of hanging its awaiter forever.
      this.failPending(new ControlError('control process exited', []));
      // stop() clears `proc` first: the tap's own shutdown is no loss.
      if (this.proc === proc) {
        // Nothing answers a later command: write() must reject it.
        this.proc = null;
        proc.kill();
        if (!this.exitSeen) for (const h of this.exitHandlers) h(CLIENT_GONE);
      }
    }
  }

  private failPending(err: Error): void {
    for (const p of this.pending) p.reject(err);
    for (const p of this.byNum.values()) p.reject(err);
    this.pending.length = 0;
    this.byNum.clear();
    this.currentNum = null;
  }

  private dispatch(ev: CtlEvent): void {
    switch (ev.kind) {
      case 'output':
        for (const h of this.outHandlers) h(ev.pane, ev.data);
        return;
      case 'extended-output':
        for (const h of this.outHandlers) h(ev.pane, ev.data, ev.ageMs);
        return;
      case 'pause': {
        // continue FIRST (quoted), then notify: a reseed triggered by the
        // callback must write its commands after the continue. A pane token
        // that is not tmux's `%N` form is never spliced into a command line.
        // The continue write is best-effort: if it throws (e.g. a broken
        // stdin pipe), the failure is recorded and onPause still runs.
        if (PANE_ID_RE.test(ev.pane)) {
          try {
            this.writeFireAndForget(continueCommand(ev.pane));
          } catch (err) {
            this.lastError = err instanceof Error ? err : new Error(String(err));
          }
        }
        for (const h of this.pauseHandlers) h(ev.pane);
        return;
      }
      case 'continue':
        for (const h of this.continueHandlers) h(ev.pane);
        return;
      case 'exit':
        this.exitSeen = true;
        for (const h of this.exitHandlers) h(ev.reason);
        return;
      case 'other': {
        const grid = parseLayoutChange(ev.line);
        if (grid !== null) for (const h of this.layoutHandlers) h(grid);
        const program = parseProgramState(ev.line);
        if (program !== null) for (const h of this.programHandlers) h(program);
        return;
      }
      case 'begin': {
        // Flags bit 1 is set only on a block answering a command THIS client
        // wrote. tmux also opens flag-0 blocks (the attach itself); one of
        // those must never be paired with a queued Pending, or every later
        // reply lands on the wrong command. A stray block is tracked as the
        // open block (its lines are dropped) without touching the queue.
        this.currentNum = ev.num;
        if ((Number.parseInt(ev.flags, 10) & 1) === 0) return;
        const pend = this.pending.shift();
        if (pend) this.byNum.set(ev.num, pend);
        return;
      }
      case 'end': {
        const pend = this.byNum.get(ev.num);
        this.byNum.delete(ev.num);
        if (this.currentNum === ev.num) this.currentNum = null;
        pend?.resolve(pend.replies);
        return;
      }
      case 'error': {
        const pend = this.byNum.get(ev.num);
        this.byNum.delete(ev.num);
        if (this.currentNum === ev.num) this.currentNum = null;
        if (pend) {
          const text = pend.replies.join('\n') || ev.flags;
          pend.reject(new ControlError(text, pend.replies));
        }
        return;
      }
      case 'reply': {
        // raw reply line for the currently open block (tmux serializes blocks).
        const pend = this.currentNum ? this.byNum.get(this.currentNum) : undefined;
        if (pend) pend.replies.push(textDecoder.decode(ev.line).replace(/\r$/, ''));
        return;
      }
      default:
        return;
    }
  }
}

/** Whether a `%exit` means the session is gone, and the program with it. The
 * control client itself is gone after any `%exit`.
 *
 *  * no reason: the session was killed or the server stopped. tmux prints the
 *    same bare line for a control client that was detached or terminated;
 *  * `server exited unexpectedly` (the server died) and `server exited`: gone.
 *
 * Any other reason names why this one client is gone while the session lives
 * on: `too far behind` (a client without pause-after that is 5 minutes
 * behind), `access not allowed` (a server-access rule) or CLIENT_GONE. */
export function exitEndsSession(reason: string): boolean {
  return reason === '' || reason.startsWith('server exited');
}
