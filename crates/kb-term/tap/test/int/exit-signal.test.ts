// The end of a terminal's program against a REAL tmux: the production tap
// stack on a private server with the shipped kb-term.conf (`remain-on-exit
// on`, so tmux itself sends nothing when the program ends).
//
// `KB_TMUX_BIN` names the tmux; unset skips the file, unless
// KB_REQUIRE_TMUX=1, which fails it. The term-int lane runs it through
// tests/term_int_reseed.rs.
import { afterEach, beforeEach, expect, test } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { connect, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { ProgramState } from '../../src/control.ts';
import { createTapStack, type TapStack } from '../../src/main.ts';
import { EnvelopeDecoder, encodeControlMessage, encodeEnvelope, ENV_CONTROL, ENV_TEXT, parseS2C } from '../../src/wire.ts';

const TMUX = process.env.KB_TMUX_BIN ?? '';
const present = TMUX !== '' && existsSync(TMUX);
if (!present && process.env.KB_REQUIRE_TMUX === '1') throw new Error('KB_REQUIRE_TMUX=1 but KB_TMUX_BIN is unset or missing');
const realTmux = test.skipIf(!present);
const CONF = join(import.meta.dir, '..', '..', '..', 'share', 'kb-term.conf');
const DEADLINE_MS = 20_000;

let dir = '';
let stack: TapStack | null = null;
let viewers: Socket[] = [];

function tmux(...args: string[]): string {
  const { TMUX: _outer, TMUX_PANE: _pane, ...env } = process.env;
  const r = spawnSync(TMUX, ['-S', join(dir, 's.sock'), '-f', CONF, ...args], { encoding: 'utf-8', env, timeout: DEADLINE_MS });
  if (r.status !== 0) throw new Error(`tmux ${args.join(' ')}: ${r.stderr}`);
  return r.stdout.trim();
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'kbt-exit-'));
});
afterEach(() => {
  for (const v of viewers) v.destroy();
  viewers = [];
  stack?.stop();
  stack = null;
  if (existsSync(join(dir, 's.sock'))) {
    try {
      tmux('kill-server');
    } catch {
      // The test ended the server itself.
    }
  }
  rmSync(dir, { recursive: true, force: true });
});

/** A program that prints and ends with `code` once `gate` exists. The pause
 * before the end is for tmux: it drops output a control client has not taken
 * yet when the pane closes. */
const gated = (gate: string, code: number): string => `until [ -e '${join(dir, gate)}' ]; do sleep 0.05; done; printf 'bye-${code}'; sleep 0.5; exit ${code}`;
const openGate = (gate: string): void => writeFileSync(join(dir, gate), '');

/** Resolves when `cond` holds; checked after each event in `on`. */
class Signal {
  private waiters: Array<() => void> = [];
  fire(): void {
    for (const w of this.waiters.splice(0)) w();
  }
  async until(what: string, cond: () => boolean): Promise<void> {
    const { promise: late, reject } = Promise.withResolvers<never>();
    const timer = setTimeout(() => reject(new Error(`no ${what} within ${DEADLINE_MS} ms`)), DEADLINE_MS);
    try {
      while (!cond()) {
        const { promise, resolve } = Promise.withResolvers<void>();
        this.waiters.push(resolve);
        await Promise.race([promise, late]);
      }
    } finally {
      clearTimeout(timer);
    }
  }
}

interface Tap {
  /** Every program state tmux reported. */
  states: ProgramState[];
  signal: Signal;
}

async function startTap(): Promise<Tap> {
  const tap: Tap = { states: [], signal: new Signal() };
  process.env.KB_TMUX_BIN = TMUX;
  stack = createTapStack({
    session: 'exitsig01',
    runDir: dir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    socket: join(dir, 's.sock'),
    epoch: 'c'.repeat(32),
  });
  stack.control.onProgram((s) => {
    tap.states.push(s);
    tap.signal.fire();
  });
  await stack.start();
  return tap;
}

interface Seen {
  codes: Array<number | null>;
  /** Everything received, in order: stream text, `<exit>` and `<resize>`. */
  text: string;
  seeded: boolean;
}

/** Join a viewer and wait for its seed. */
async function joinViewer(tap: Tap): Promise<Seen> {
  const seen: Seen = { codes: [], text: '', seeded: false };
  const socket = connect(stack!.server.sockPath);
  viewers.push(socket);
  const dec = new EnvelopeDecoder();
  socket.on('connect', () => {
    socket.write(encodeEnvelope(ENV_CONTROL, new TextEncoder().encode(encodeControlMessage({ t: 'viewer-open', viewer: `v${viewers.length}`, profile: 'desktop', resume: null }))));
  });
  socket.on('data', (chunk: Buffer) => {
    for (const env of dec.push(new Uint8Array(chunk))) {
      const frame = parseS2C(env.body).frame;
      if (env.kind !== ENV_TEXT) {
        seen.text += Buffer.from(frame.subarray(8)).toString('utf-8');
        continue;
      }
      const f = JSON.parse(Buffer.from(frame).toString('utf-8')) as { t: string; code?: number | null };
      if (f.t === 'seed') seen.seeded = true;
      if (f.t === 'exit') seen.codes.push(f.code ?? null);
      if (f.t === 'exit' || f.t === 'resize') seen.text += `<${f.t}>`;
    }
    tap.signal.fire();
  });
  await tap.signal.until('seed', () => seen.seeded);
  return seen;
}

const last = (tap: Tap): ProgramState | undefined => tap.states[tap.states.length - 1];

realTmux('a_program_that_exits_ends_the_terminal_once_and_a_respawn_arms_it_again', async () => {
  tmux('new-session', '-d', '-s', 'kb', '-x', '80', '-y', '24', gated('g3', 3));
  const tap = await startTap();
  const seen = await joinViewer(tap);
  await tap.signal.until('live report', () => last(tap)?.dead === false);
  openGate('g3');
  await tap.signal.until('exit frame', () => seen.codes.length > 0);
  expect(seen.codes).toEqual([3]);
  // The program's last bytes come first.
  expect(seen.text.slice(-11)).toBe('bye-3<exit>');
  // The dead screen is still there for a viewer that joins now.
  const late = await joinViewer(tap);
  await tap.signal.until('dead screen', () => late.text.includes('bye-3'));

  tmux('respawn-pane', '-t', 'kb', gated('g4', 4));
  await tap.signal.until('live again', () => last(tap)?.dead === false);
  expect(seen.codes).toEqual([3]);
  openGate('g4');
  await tap.signal.until('second exit frame', () => seen.codes.length > 1);
  expect(seen.codes).toEqual([3, 4]);

  // The dead session is removed later: no further exit frame.
  const exited = Promise.withResolvers<void>();
  stack!.control.onExit(() => exited.resolve());
  tmux('kill-session', '-t', 'kb');
  await exited.promise;
  stack!.server.setGrid(90, 30); // arrives behind anything the `%exit` sent
  await tap.signal.until('resize', () => seen.text.endsWith('<resize>'));
  expect(seen.codes).toEqual([3, 4]);
}, 60_000);

realTmux('a_killed_program_ends_the_terminal_with_no_code', async () => {
  tmux('new-session', '-d', '-s', 'kb', '-x', '80', '-y', '24', 'exec sleep 300');
  const tap = await startTap();
  const seen = await joinViewer(tap);
  process.kill(Number(tmux('display-message', '-p', '-t', 'kb', '#{pane_pid}')), 'SIGKILL');
  await tap.signal.until('exit frame', () => seen.codes.length > 0);
  expect(seen.codes).toEqual([null]);
}, 60_000);

realTmux('a_pane_that_dies_beside_a_live_one_does_not_end_the_terminal', async () => {
  tmux('new-session', '-d', '-s', 'kb', '-x', '80', '-y', '24', gated('g5', 5));
  const tap = await startTap();
  const seen = await joinViewer(tap);
  // tmux reports each change: the new live pane, then its end.
  await tap.signal.until('first report', () => tap.states.length === 1);
  tmux('split-window', '-t', 'kb', gated('g6', 6));
  await tap.signal.until('report with two live panes', () => tap.states.length === 2);
  openGate('g6');
  await tap.signal.until('report with one dead pane', () => tap.states.length === 3);
  expect(tap.states.every((s) => !s.dead)).toBe(true);
  expect(seen.codes).toEqual([]);
  openGate('g5');
  await tap.signal.until('exit frame', () => seen.codes.length > 0);
  expect(seen.codes).toEqual([5]);
}, 60_000);

realTmux('a_tap_that_attaches_to_a_dead_pane_learns_it', async () => {
  tmux('new-session', '-d', '-s', 'kb', '-x', '80', '-y', '24', 'exit 7');
  const tap = await startTap();
  await tap.signal.until('first report', () => tap.states.length > 0);
  expect(tap.states[0]).toEqual({ dead: true, code: 7 });
}, 60_000);
