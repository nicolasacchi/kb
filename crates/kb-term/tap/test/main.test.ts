// main.ts production wiring seam tests (integration audit F1/F7/F11): the
// whole chain control-%output -> QueryStripper -> GraphicsExtractor ->
// withhold -> ring -> twin -> viewer, driven through the real createTapStack
// with a fake control spawn (no tmux) and a real unix-socket viewer. Plus the
// --pins/--version/validation surface and the compiled-binary smoke.
import { test, expect } from 'bun:test';
import { createHash } from 'node:crypto';
import { chmodSync, mkdtempSync, rmSync, existsSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { PINS_JSON, SESSION_RE, TAP_VERSION, UNSTAMPED_TAP_VERSION, createTapStack, parseArgs, stampedTapVersion } from '../src/main.ts';
import { connect, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { makePng } from './helpers-graphics.ts';
import type { SpawnedProcess } from '../src/control.ts';
import { makeTwin, type Twin } from '../src/twin.ts';
import { SYNC_STALL_MS } from '../src/viewers.ts';
import { EnvelopeDecoder, decodeTextFrame, encodeControlMessage, encodeEnvelope, ENV_CONTROL, ENV_TEXT, ENV_BINARY, parseS2C } from '../src/wire.ts';

const enc = (s: string) => new TextEncoder().encode(s);
const sha = (buf: Uint8Array) => createHash('sha256').update(Buffer.from(buf)).digest('hex');

// ---------------------------------------------------------------- fake spawn
class FakeStdout implements AsyncIterable<Uint8Array> {
  private queue: Uint8Array[] = [];
  private waiter: ((v: IteratorResult<Uint8Array>) => void) | null = null;

  [Symbol.asyncIterator](): AsyncIterator<Uint8Array> {
    const self = this;
    return {
      next(): Promise<IteratorResult<Uint8Array>> {
        if (self.queue.length > 0) return Promise.resolve({ value: self.queue.shift()!, done: false });
        return new Promise((resolve) => {
          self.waiter = resolve;
        });
      },
    };
  }

  push(s: string): void {
    const bytes = enc(s);
    if (this.waiter) {
      const w = this.waiter;
      this.waiter = null;
      w({ value: bytes, done: false });
    } else {
      this.queue.push(bytes);
    }
  }
}

class FakeSpawn {
  argv: string[] = [];
  writes: string[] = [];
  stdout = new FakeStdout();
  killed = false;

  fn = (argv: string[]): SpawnedProcess => {
    this.argv = argv;
    return {
      stdin: { write: (d: string) => (this.writes.push(d), d.length) },
      stdout: this.stdout,
      kill: () => {
        this.killed = true;
      },
    };
  };
}

// ----------------------------------------------------------------- helpers
/** The reply block to the pane-state subscription, the last line the tap
 * writes at attach (after the pause-after line, block 1). */
const SUBSCRIBED = '%begin 1001 1 1\n%end 1001 1 1\n';

async function waitUntil(cond: () => boolean, what: string, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!cond()) {
    if (Date.now() > deadline) throw new Error(`waitUntil timeout: ${what}`);
    await Bun.sleep(5);
  }
}

/** Feed a decoded %output payload: ESC -> \033 octal like real tmux. */
/** Feed a decoded %output payload: ESC -> \033, backslash -> \134, like real tmux. */
function octal(pane: string, data: string): string {
  return `%output ${pane} ${data.replaceAll('\\', '\\134').replaceAll('\x1b', '\\033')}\n`;
}

interface Captured {
  texts: string[];
  binaries: Uint8Array[];
  closed: boolean;
}

function capture(): Captured {
  return { texts: [], binaries: [], closed: false };
}

/** Open a real viewer connection; viewer-open carries no resume (full join). */
function openViewer(sockPath: string, cap: Captured): Promise<Socket> {
  return new Promise((resolve, reject) => {
    const socket = connect(sockPath);
    const dec = new EnvelopeDecoder();
    socket.on('error', reject);
    socket.on('connect', () => {
      resolve(socket);
      socket.write(encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-open', viewer: 'v1', profile: 'desktop', resume: null }))));
    });
    socket.on('data', (chunk: Buffer) => {
      for (const env of dec.push(new Uint8Array(chunk))) {
        if (env.kind === ENV_TEXT) {
          cap.texts.push(Buffer.from(parseS2C(env.body).frame).toString('utf-8'));
        } else if (env.kind === ENV_BINARY) {
          cap.binaries.push(parseS2C(env.body).frame.slice(8)); // strip 8-byte offset
        }
      }
    });
    socket.on('close', () => {
      cap.closed = true;
    });
  });
}

function concat(parts: Uint8Array[]): Uint8Array {
  const total = parts.reduce((a, b) => a + b.length, 0);
  const out = new Uint8Array(total);
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

// ------------------------------------------------------------------- tests
// The runner starts the tap with only --session/--run-dir; its tmux
// server names the one session `kb`. Attaching to the terminal id (the
// old default) never finds a session, so no control client ever appears
// and every real launch times out (term-int: "tap did not attach").
test('default_attach_target_is_the_runner_tmux_session_kb', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt12-main-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'attach001',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    const t = fake.argv.indexOf('-t');
    expect(t).toBeGreaterThan(0);
    expect(fake.argv[t + 1]).toBe('kb');
    expect(fake.argv).toContain(join(runDir, 's', 'attach001.sock'));
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_control_to_viewer_end_to_end', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'seam00001',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    // Viewer joins BEFORE any pane output: seed is empty, then live bytes.
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"hello"')), 'hello');

    // One control line carrying: a stripped query (ESC[6n DSR), plain-text
    // bytes, and a kitty image transmission (must become an imagedef).
    const png = makePng(8, 8, 33);
    const b64 = Buffer.from(png).toString('base64');
    const image = `a=t,f=100,i=7;${b64}`;
    const lines =
      octal('%0', '\x1b[6nhello') +
      octal('%0', `\x1b_G${image}\x1b\\`) +
      octal('%0', '\x1b_Ga=p,U=1,q=2,i=7,p=7,c=8,r=8\x1b\\') +
      octal('%0', '\x1b[1;31mworld\x1b[0m');
    fake.stdout.push(lines);

    // The imagedef marker must reach the viewer; the DSR query and the APC
    // body must not.
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"imagedef"')), 'imagedef');
    await waitUntil(() => stack.server.head > 0, 'ring head advanced');
    const imagedef = cap.texts.find((t) => t.includes('"t":"imagedef"'))!;
    const parsed = JSON.parse(imagedef) as Record<string, unknown>;
    expect(parsed['seq']).toBeGreaterThan(0);
    expect(parsed['sha256']).toBe(sha(png));

    // Live binary frames after the seed are exactly the stripped, de-imaged
    // stream: the DSR query and the APC body never reach the viewer.
    await waitUntil(() => cap.binaries.length > 0, 'live bytes');
    const seedText = cap.texts.find((t) => t.includes('"t":"seed"'));
    const seedObj = (seedText === undefined ? {} : JSON.parse(seedText)) as Record<string, unknown>;
    const seedLenRaw = seedObj['len'];
    let skip = typeof seedLenRaw === 'number' ? seedLenRaw : 0;
    const liveParts: Uint8Array[] = [];
    for (const b of cap.binaries) {
      if (skip >= b.length) {
        skip -= b.length;
        continue;
      }
      liveParts.push(b.slice(skip));
      skip = 0;
    }
    const live = concat(liveParts);
    const expected = enc('hello\x1b[1;31mworld\x1b[0m');
    expect(sha(live)).toBe(sha(expected));
    expect(stack.server.head).toBe(expected.length);
    socket.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_sync_stuck_yields_busy_and_close', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  // The server reads the test's clock: the join deadline is reached by
  // stepping it, and the frame's stall bound (which would end the frame and
  // let the join land) is never reached, however slow the machine is.
  let now = 1_000_000;
  const joinWaitMs = 300;
  expect(joinWaitMs + 1).toBeLessThan(SYNC_STALL_MS);
  const stack = createTapStack({
    session: 'syncbusy1',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs,
    now: () => now,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    // Open a synchronized frame that is still open at the join deadline:
    // the join must go busy and the viewer must be closed.
    fake.stdout.push(octal('%0', '\x1b[?2026h'));
    await waitUntil(() => stack.server.head > 0, 'frame head');
    const head = stack.server.head;
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    // A join fixes its deadline when it starts: step the clock only then.
    await waitUntil(() => stack.server.pendingJoinCount === 1, 'the join waits inside the frame');
    expect(cap.texts).toEqual([]);
    now += joinWaitMs + 1;
    await waitUntil(() => cap.texts.some((t) => t.includes('"busy"')), 'busy frame');
    await waitUntil(() => cap.closed, 'viewer closed');
    // The frame was open throughout: nothing ended it for the join.
    expect(stack.server.withholder.syncOn).toBe(true);
    expect(stack.server.head).toBe(head);
    socket.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// The stall bound of a synchronized frame measures the producer, not the
// viewer stream. A chunked kitty image inside a frame is swallowed by the
// graphics stage chunk by chunk, so the stream gets nothing for as long as
// the image takes; the frame is being written all that time and must stay
// open. Only real silence ends it.
test('seam_image_chunks_inside_a_sync_frame_keep_it_open_until_the_producer_goes_silent', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  let now = 1_000_000;
  const stack = createTapStack({
    session: 'syncimg01',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
    now: () => now,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    fake.stdout.push(octal('%0', '\x1b[?2026h'));
    await waitUntil(() => stack.server.withholder.syncOn, 'frame open');
    const head = stack.server.head;
    // Ten non-final chunks, 300 ms apart: 3 s with no byte in the stream.
    for (let i = 0; i < 10; i++) {
      now += 300;
      fake.stdout.push(octal('%0', `\x1b_G${i === 0 ? 'a=t,f=100,q=2,i=7,m=1' : 'q=2,m=1'};AAAA\x1b\\`));
      await waitUntil(() => stack.gfx.stats.chunks === i + 1, `chunk ${i} swallowed`);
      expect(stack.server.endStalledSyncFrame()).toBe(false);
    }
    expect(stack.server.withholder.syncOn).toBe(true);
    expect(stack.server.head).toBe(head);
    // The producer stops: one tick short of the bound the frame is still
    // open, at the bound the tap ends it.
    now += SYNC_STALL_MS - 1;
    expect(stack.server.endStalledSyncFrame()).toBe(false);
    now += 1;
    expect(stack.server.endStalledSyncFrame()).toBe(true);
    expect(stack.server.withholder.syncOn).toBe(false);
    expect(stack.server.head).toBe(head + '\x1b[?2026l'.length);
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_mid_sequence_waits_for_strip_pending_to_clear', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'midseq001',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    // Half a CSI: the stripper holds it (pending > 0), so the join must wait
    // rather than seed mid-escape.
    fake.stdout.push(octal('%0', 'hi\x1b['));
    await waitUntil(() => stack.server.head > 0, 'first bytes in ring');
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    await Bun.sleep(100);
    expect(cap.texts.some((t) => t.includes('"t":"seed"'))).toBe(false);
    // Complete the sequence: the join may now proceed.
    fake.stdout.push(octal('%0', '1;31mbye'));
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"seed"')), 'seed after completion');
    socket.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_media_stub_advances_offsets_and_counts', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'media0001',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"hello"')), 'hello');
    // IIP sequence: ESC]1337;File=inline=1:<b64>BEL.
    const payload = Buffer.from('fake-iip-bytes').toString('base64');
    fake.stdout.push(octal('%0', '\x1b]1337;File=inline=1:' + payload + '\x07'));
    await waitUntil(() => stack.gfx.stats.iip + stack.gfx.stats.sixel > 0, 'media extracted');
    // The stub is stream bytes with real offsets (cursor-rule acceptance):
    // head advanced by exactly the stub length, not a silent drop.
    const origBytes = enc(`\x1b]1337;File=inline=1:${payload}`);
    const stubLen = enc(`\x1b]7746 ; kb-media ; iip ; ${sha(origBytes)} ; ${origBytes.length} \x1b\\`).length;
    expect(stack.server.head).toBe(stubLen);
    socket.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// --------------------------------------------------------- reseed seam

/** %begin/%end reply block: lines are the command's reply lines. */
function block(num: number, lines: string[]): string {
  return `%begin 1000 ${num} 1\n${lines.map((l) => `${l}\n`).join('')}%end 1000 ${num} 1\n`;
}

/**
 * A real twin behind a recording proxy: every feed call is recorded (so
 * exactly-once and withheld-byte assertions are direct), one feed payload
 * containing `gateOn` (substring) parks on a releasable deferred (so the
 * test can land mid-attempt output deterministically), and resets are
 * counted.
 */
function recordingTwin(inner: Twin, gateOn: string) {
  const feeds: string[] = [];
  let release: ((v: Promise<void>) => void) | null = null;
  const rec = {
    feeds,
    resets: 0,
    released: false,
    releaseGated(): void {
      rec.released = true;
      release?.(inner.feed(enc('')));
    },
  };
  const twin = {
    term: inner.term,
    serialize: inner.serialize,
    cols: inner.cols,
    rows: inner.rows,
    widthPin: inner.widthPin,
    feed: (b: Uint8Array | string): Promise<void> => {
      const s = typeof b === 'string' ? b : Buffer.from(b).toString('utf-8');
      feeds.push(s);
      if (!rec.released && s.includes(gateOn)) {
        return new Promise<void>((resolve) => {
          release = (p: Promise<void>) => {
            void p.then(() => inner.feed(b)).then(resolve);
          };
        });
      }
      return inner.feed(b);
    },
    reset: () => {
      rec.resets++;
      inner.reset();
    },
    resize: (c: number, r: number) => inner.resize(c, r),
    dispose: () => inner.dispose(),
    repliesDropped: () => inner.repliesDropped(),
    lineCount: (w: 'normal' | 'alt') => inner.lineCount(w),
  } as Twin;
  return { rec, twin };
}

// Reseed through createTapStack: output after B must reach the twin
// EXACTLY ONCE (only via the resumed chain, post-withhold), the withhold
// mouse-enable must never be reintroduced, and the seed a late viewer
// gets afterwards carries the capture + post-B bytes.
test('seam_reseed_handover_feeds_post_B_bytes_exactly_once_post_withhold', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  const inner = makeTwin(80, 24);
  const { rec, twin } = recordingTwin(inner, 'reseeded');
  const stack = createTapStack({
    session: 'reseed001',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    twin,
    quiesceMs: 0,
    joinWaitMs: 3000,
  });
  const starting = stack.start();
  fake.stdout.push(block(0, []));
  fake.stdout.push(block(1, []));
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"hello"')), 'pre-reseed hello');
    fake.stdout.push(octal('%0', 'PRE'));
    await waitUntil(() => rec.feeds.some((f) => f.includes('PRE')), 'PRE reached twin');

    fake.stdout.push('%pause %0\n');
    await waitUntil(() => fake.writes.length >= 3, 'pause continue + reseed batch written');
    fake.stdout.push(block(2, [])); // continue ack
    fake.stdout.push(block(3, ['A 0 0 0']));
    fake.stdout.push(block(4, ['reseeded-content']));
    fake.stdout.push(block(5, []));
    fake.stdout.push(block(6, ['B 0 0 0']));
    fake.stdout.push(block(7, []));
    await waitUntil(() => rec.feeds.some((f) => f.includes('reseeded-content')), 'capture feed parked');
    // Post-B output, while the attempt is parked on the capture feed:
    // a withheld main-screen mouse enable (must never reach the twin)
    // plus plain bytes (must reach it exactly once, after the capture).
    // A CUP to row 2 puts them on a fresh line so they cannot overwrite
    // the restored capture line in the seed.
    fake.stdout.push(octal('%0', '\x1b[2;1HAFTER-B\x1b[?1000htail'));
    await waitUntil(() => stack.server.head >= 3 + 17, 'post-B bytes in ring');
    rec.releaseGated();
    await waitUntil(() => rec.feeds.some((f) => f.includes('AFTER-Btail')), 'post-B fed via chain');

    // Exactly once: the reseed queue must not have fed them too, and no
    // feed may carry the withheld mouse enable.
    expect(rec.feeds.filter((f) => f.includes('AFTER-B')).length).toBe(1);
    expect(rec.feeds.filter((f) => f.includes('PRE')).length).toBe(1);
    expect(rec.feeds.filter((f) => f.includes('reseeded-content')).length).toBe(1);
    expect(rec.feeds.some((f) => f.includes('?1000h'))).toBe(false);
    const afterIdx = rec.feeds.findIndex((f) => f.includes('AFTER-Btail'));
    const capIdx = rec.feeds.findIndex((f) => f.includes('reseeded-content'));
    expect(afterIdx).toBeGreaterThan(capIdx);
    expect(rec.resets).toBe(1);
    // The live viewer receives the post-B bytes exactly once, in order.
    await waitUntil(() => Buffer.concat(cap.binaries.map((b) => Buffer.from(b))).toString('utf-8').includes('AFTER-Btail'), 'viewer live post-B');
    const liveText = Buffer.concat(cap.binaries.map((b) => Buffer.from(b))).toString('utf-8');
    expect(liveText.split('AFTER-Btail').length - 1).toBe(1);

    // A late viewer joins and its seed carries capture + post-B bytes.
    const cap2 = capture();
    const socket2 = await openViewer(stack.server.sockPath, cap2);
    await waitUntil(() => cap2.texts.some((t) => t.includes('"t":"seed"')), 'post-reseed seed');
    const seedText = cap2.texts.find((t) => t.includes('"t":"seed"'));
    const seedLen = (seedText === undefined ? 0 : (JSON.parse(seedText) as Record<string, unknown>)['len']) as number;
    expect(typeof seedLen).toBe('number');
    // The seed text frame and its binary payload frames are separate
    // socket data events: wait for the payload bytes too.
    await waitUntil(() => cap2.binaries.reduce((a, b) => a + b.length, 0) >= seedLen, 'seed bytes landed');
    // The seed payload is the first seedLen binary bytes on this
    // connection (the seed text frame precedes them).
    let remaining = seedLen;
    const seedParts: Uint8Array[] = [];
    for (const b of cap2.binaries) {
      if (remaining <= 0) break;
      seedParts.push(b.slice(0, remaining));
      remaining -= b.length;
    }
    const seedBytes = Buffer.concat(seedParts.map((b) => Buffer.from(b))).toString('utf-8');
    expect(seedBytes).toContain('reseeded-content');
    expect(seedBytes).toContain('AFTER-Btail');
    socket.destroy();
    socket2.destroy();
  } finally {
    stack.stop();
    inner.dispose();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// A second pause during a slow reseed must serialize behind it: the
// second batch is not written until the first reseed completes, each
// capture resets exactly once, and mid-flight output lands exactly once.
test('seam_overlapping_pause_serializes_reseeds', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-main-'));
  const fake = new FakeSpawn();
  const inner = makeTwin(80, 24);
  const { rec, twin } = recordingTwin(inner, 'first-capture');
  const stack = createTapStack({
    session: 'reseed002',
    runDir,
    harness: 'omp',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    twin,
    quiesceMs: 0,
    joinWaitMs: 3000,
  });
  const starting = stack.start();
  fake.stdout.push(block(0, []));
  fake.stdout.push(block(1, []));
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    fake.stdout.push(octal('%0', 'PRE'));
    await waitUntil(() => rec.feeds.some((f) => f.includes('PRE')), 'PRE reached twin');

    fake.stdout.push('%pause %0\n');
    await waitUntil(() => fake.writes.length >= 3, 'first batch written');
    fake.stdout.push(block(2, [])); // continue 1 ack
    fake.stdout.push(block(3, ['A 0 5 0']));
    fake.stdout.push(block(4, ['first-capture']));
    fake.stdout.push(block(5, []));
    fake.stdout.push(block(6, ['B 0 5 0']));
    fake.stdout.push(block(7, []));
    await waitUntil(() => rec.feeds.some((f) => f.includes('first-capture')), 'first capture parked');

    // Second pause DURING the first (gated) reseed: its continue is
    // written immediately, but its capture batch must queue behind the
    // first reseed and NOT be written yet.
    fake.stdout.push('%pause %0\n');
    await waitUntil(() => fake.writes.length >= 4, 'second continue written');
    // A wall-clock settle is required here: this asserts the ABSENCE of
    // the second batch write, and the only way it could appear is via the
    // (gated) first reseed completing.
    await Bun.sleep(100);
    expect(fake.writes.length).toBe(4);
    // Mid-flight output during both reseeds.
    fake.stdout.push(octal('%0', 'MID'));
    await waitUntil(() => stack.server.head >= 6, 'MID in ring');

    rec.releaseGated();
    await waitUntil(() => fake.writes.length >= 5, 'second batch written after first reseed');
    // Order of pending resolution: continue-2 ack, then the second batch.
    fake.stdout.push(block(8, []));
    fake.stdout.push(block(9, ['A 0 7 0']));
    fake.stdout.push(block(10, ['second-capture']));
    fake.stdout.push(block(11, []));
    fake.stdout.push(block(12, ['B 0 7 0']));
    fake.stdout.push(block(13, []));
    await waitUntil(() => rec.feeds.some((f) => f.includes('second-capture')), 'second capture fed');
    await waitUntil(() => rec.feeds.some((f) => f === 'MID'), 'MID fed exactly once');

    expect(rec.feeds.filter((f) => f === 'MID').length).toBe(1);
    expect(rec.feeds.filter((f) => f.includes('first-capture')).length).toBe(1);
    expect(rec.feeds.filter((f) => f.includes('second-capture')).length).toBe(1);
    expect(rec.resets).toBe(2);
    const firstIdx = rec.feeds.findIndex((f) => f.includes('first-capture'));
    const secondIdx = rec.feeds.findIndex((f) => f.includes('second-capture'));
    expect(secondIdx).toBeGreaterThan(firstIdx);
    // MID (enqueued during reseed 1) must feed before reseed 2's reset:
    // reseed 2 drains the pre-pause chain, so MID resolves into the
    // pre-capture twin and the second capture re-supplies its effect.
    const midIdx = rec.feeds.findIndex((f) => f === 'MID');
    expect(midIdx).toBeLessThan(secondIdx);
  } finally {
    stack.stop();
    inner.dispose();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// ------------------------------------------------------- CLI surface tests
test('parse_args_extracts_all_stack_flags', () => {
  const a = parseArgs([
    '--session', 'abcd1234', '--run-dir', '/run/kb-term', '--harness', 'omp',
    '--cols', '100', '--rows', '30', '--bound-sid', 'sid-x', '--pane-id', '%3',
    '--socket', '/run/kb-term/s/abcd1234.sock', '--session-name', 'abcd1234',
  ]);
  expect(a.session).toBe('abcd1234');
  expect(a.runDir).toBe('/run/kb-term');
  expect(a.harness).toBe('omp');
  expect(a.cols).toBe(100);
  expect(a.rows).toBe(30);
  expect(a.boundSid).toBe('sid-x');
  expect(a.paneId).toBe('%3');
  expect(a.socket).toBe('/run/kb-term/s/abcd1234.sock');
  expect(a.sessionName).toBe('abcd1234');
  expect(a.version).toBeUndefined();
  expect(a.pins).toBeUndefined();
});

test('pins_report_true_build_pins_as_json_map', () => {
  const pins = JSON.parse(PINS_JSON) as Record<string, string>;
  expect(pins['@xterm/headless']).toBe('6.0.0');
  expect(pins['@xterm/addon-serialize']).toBe('0.14.0');
  expect(pins['@xterm/addon-unicode-graphemes']).toBe('0.4.0');
  expect(pins['@xterm/addon-unicode11']).toBe('0.9.0');
  // Sanity: wire.ts parsing is available; --pins is a JSON map consumed by
  // kb-term doctor's probe_tap_pins. Pins match tap/package.json dependencies.
  expect(decodeTextFrame('{"t":"ping"}').kind).toBe('known');
});

test('session_validation_rejects_path_traversal', () => {
  expect(SESSION_RE.test('abcd1234')).toBe(true);
  expect(SESSION_RE.test('a1b2c3d4e5f6')).toBe(true);
  expect(SESSION_RE.test('../evil')).toBe(false);
  expect(SESSION_RE.test('abc')).toBe(false);
  expect(SESSION_RE.test('..%2f..')).toBe(false);
  expect(SESSION_RE.test('ABC12345')).toBe(false);
  expect(SESSION_RE.test('ab cd1234')).toBe(false);
});

// ------------------------------------------------ compiled-binary smoke
test('compiled_binary_smoke_pins_version_placeholder_and_listen', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'kbt7-smoke-'));
  const bin = join(dir, 'kb-tap');
  const build = spawnSync('bun', ['build', '--compile', 'src/main.ts', '--outfile', bin], {
    cwd: process.cwd(),
    encoding: 'utf-8',
    timeout: 300_000,
  });
  try {
    expect(build.status).toBe(0);
    expect(existsSync(bin)).toBe(true);

    const bare = spawnSync(bin, [], { encoding: 'utf-8', timeout: 30_000 });
    expect(bare.status).toBe(0);
    expect((bare.stdout as string).trim()).toBe('kb-tap placeholder');

    const version = spawnSync(bin, ['--version'], { encoding: 'utf-8', timeout: 30_000 });
    expect(version.status).toBe(0);
    expect((version.stdout as string).startsWith('kb-tap ')).toBe(true);
    // Unstamped build: the dev marker, never a bare `0.0.0`.
    expect((version.stdout as string).trim()).toBe(`kb-tap ${UNSTAMPED_TAP_VERSION}`);

    const pins = spawnSync(bin, ['--pins'], { encoding: 'utf-8', timeout: 30_000 });
    expect(pins.status).toBe(0);
    const parsed = JSON.parse((pins.stdout as string).trim()) as Record<string, string>;
    expect(parsed['@xterm/headless']).toBe('6.0.0');
    expect(parsed['@xterm/addon-serialize']).toBe('0.14.0');

    const badSession = spawnSync(bin, ['--session', '../evil', '--run-dir', dir], {
      encoding: 'utf-8',
      timeout: 30_000,
    });
    expect(badSession.status).toBe(2);

    // A real --session run must boot the tap and create tap.sock (this is
    // what CI's old bare-placeholder smoke never exercised). Control attach
    // needs a live fake tmux that answers the pause-after write's
    // %begin/%end block; then poll for the socket and kill the binary.
    const fakeTmux = join(dir, 'fake-tmux');
    writeFileSync(fakeTmux, '#!/bin/sh\nwhile IFS= read -r _line; do\n  printf "%%begin 0 1 1\\n%%end 0 1 1\\n"\ndone\n');
    chmodSync(fakeTmux, 0o755);
    const runDir = join(dir, 'run');
    const proc = Bun.spawn([bin, '--session', 'smoke0001', '--run-dir', runDir, '--harness', 'omp'], {
      env: { ...process.env, KB_TMUX_BIN: fakeTmux },
      stdout: 'ignore',
      stderr: 'ignore',
    });
    const sock = join(runDir, 's', 'smoke0001', 'tap.sock');
    let sawSock = false;
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline) {
      if (existsSync(sock)) {
        sawSock = true;
        break;
      }
      if (proc.exitCode !== null) break;
      await Bun.sleep(100);
    }
    proc.kill();
    expect(sawSock).toBe(true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// ------------------------------------------------ version stamping (FXVER)
test('tap_version_normalises_a_stamp_and_never_reports_a_bare_zero', () => {
  expect(stampedTapVersion('v0.52.1')).toBe('0.52.1');
  expect(stampedTapVersion('0.52.1')).toBe('0.52.1');
  expect(stampedTapVersion('main-0123456789ab')).toBe('main-0123456789ab');
  expect(stampedTapVersion(' v1.2 ')).toBe('1.2');
  expect(stampedTapVersion('vx')).toBe('vx');
  expect(stampedTapVersion(undefined)).toBe('0.0.0-dev');
  expect(stampedTapVersion('')).toBe('0.0.0-dev');
  expect(UNSTAMPED_TAP_VERSION).not.toBe('0.0.0');
  // Under `bun test` nothing defines KB_TAP_VERSION: the dev marker.
  expect(TAP_VERSION).toBe('0.0.0-dev');
});

test('compiled_binary_reports_the_define_d_version', () => {
  const dir = mkdtempSync(join(tmpdir(), 'kbt-ver-'));
  const bin = join(dir, 'kb-tap');
  const build = spawnSync(
    'bun',
    ['build', '--compile', '--define', 'KB_TAP_VERSION="v9.8.7"', 'src/main.ts', '--outfile', bin],
    { cwd: process.cwd(), encoding: 'utf-8', timeout: 300_000 },
  );
  try {
    expect(build.status).toBe(0);
    const version = spawnSync(bin, ['--version'], { encoding: 'utf-8', timeout: 30_000 });
    expect(version.status).toBe(0);
    expect((version.stdout as string).trim()).toBe('kb-tap 9.8.7');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// ----------------------------------------------------- FUATTACH: grid follows take-size
interface RowReader {
  buffer: { active: { getLine(i: number): { translateToString(trim: boolean): string } | undefined } };
}
/** `octal` for payloads with CR/LF: real tmux escapes every byte below 0x20. */
const octalCtl = (pane: string, data: string): string =>
  `%output ${pane} ${data
    .replaceAll('\\', '\\134')
    .replaceAll('\x1b', '\\033')
    .replaceAll('\r', '\\015')
    .replaceAll('\n', '\\012')}\n`;
const row = (twin: Twin, i: number): string | undefined => (twin.term as unknown as RowReader).buffer.active.getLine(i)?.translateToString(true);

test('seam_take_size_resizes_the_twin_marks_live_viewers_and_seeds_late_joiners_at_the_new_grid', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'gridsize1',
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    // A live viewer on the launch grid.
    const first = capture();
    const s1 = await openViewer(stack.server.sockPath, first);
    await waitUntil(() => first.texts.some((t) => t.includes('"t":"seed"')), 'first seed');
    const firstProfile = JSON.parse(first.texts.find((t) => t.includes('"t":"profile"'))!) as Record<string, unknown>;
    expect(firstProfile['cols']).toBe(80);
    expect(firstProfile['rows']).toBe(24);

    // A client takes the grid: tmux announces the new window size, then the
    // program redraws for it (a 150-cell line, and a write to row 30).
    const wide = 'x'.repeat(150);
    const layout = '%layout-change @0 a9fd,160x30,0,0,0 a9fd,160x30,0,0,0 *\n';
    fake.stdout.push(layout + octalCtl('%0', `${wide}\r\n\x1b[30;1Hbottom`));
    await waitUntil(() => first.texts.some((t) => t.includes('"t":"resize"')), 'resize marker');
    const resize = JSON.parse(first.texts.find((t) => t.includes('"t":"resize"'))!) as Record<string, unknown>;
    expect(resize['cols']).toBe(160);
    expect(resize['rows']).toBe(30);
    // The marker sits BEFORE the redraw bytes in the stream.
    expect(resize['offset']).toBe(0);
    await waitUntil(() => stack.server.head > 0, 'redraw bytes');

    // tmux announcing the same size again changes nothing.
    fake.stdout.push(layout);
    await Bun.sleep(50);
    expect(first.texts.filter((t) => t.includes('"t":"resize"')).length).toBe(1);

    // A second viewer joins late: its profile and its seed are at the new grid.
    s1.destroy();
    await waitUntil(() => stack.server.viewerCount === 0, 'first viewer gone');
    const second = capture();
    const s2 = await openViewer(stack.server.sockPath, second);
    await waitUntil(() => second.texts.some((t) => t.includes('"t":"seed"')) && second.binaries.length > 0, 'late seed');
    const profile = JSON.parse(second.texts.find((t) => t.includes('"t":"profile"'))!) as Record<string, unknown>;
    expect(profile['cols']).toBe(160);
    expect(profile['rows']).toBe(30);
    // The twin itself is at the new size and parsed the redraw there: the
    // 150-cell line is ONE row and row 30 exists.
    expect(stack.twin.cols).toBe(160);
    expect(stack.twin.rows).toBe(30);
    expect(row(stack.twin, 0)).toBe(wide);
    expect(row(stack.twin, 29)).toBe('bottom');
    // Replaying the late joiner's seed into a terminal of the session's size
    // reproduces the screen.
    const replica = makeTwin(160, 30);
    await replica.feed(concat(second.binaries));
    expect(row(replica, 0)).toBe(wide);
    expect(row(replica, 29)).toBe('bottom');
    replica.dispose();
    s2.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_sync_grid_adopts_the_size_tmux_reports_after_a_restart', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'gridsync01',
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    const sync = stack.syncGrid();
    expect(fake.writes[fake.writes.length - 1]).toBe("display-message -p '#{window_width} #{window_height}'\n");
    fake.stdout.push('%begin 1000 2 1\n100 30\n%end 1000 2 1\n');
    await sync;
    await waitUntil(() => stack.twin.cols === 100, 'twin resized');
    expect(stack.twin.rows).toBe(30);
    const cap = capture();
    const socket = await openViewer(stack.server.sockPath, cap);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"profile"')), 'profile');
    const profile = JSON.parse(cap.texts.find((t) => t.includes('"t":"profile"'))!) as Record<string, unknown>;
    expect(profile['cols']).toBe(100);
    expect(profile['rows']).toBe(30);
    socket.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// FSR2: a tap (re)started while the pane is already on the alternate screen
// never sees the ?1049h; the stream-derived flag starts false and would strip
// the app's next mouse re-enable. syncAlt asks tmux and seeds the flag (and
// reseeds the twin so a joiner gets the alt content + the pane's modes).
test('seam_sync_alt_seeds_the_withholder_from_tmux_alternate_on_and_reseeds', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-alt-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'altsync001',
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    expect(stack.server.withholder.alt).toBe(false);
    const sync = stack.syncAlt();
    expect(fake.writes[fake.writes.length - 1]).toBe("display-message -p '#{pane_id} #{alternate_on}'\n");
    fake.stdout.push('%begin 1000 2 1\n%4 1\n%end 1000 2 1\n');
    await sync;
    expect(stack.server.withholder.alt).toBe(true);
    // The twin is rebuilt from tmux: the reseed batch (capture-pane) goes out.
    await waitUntil(() => fake.writes.some((w) => w.includes('capture-pane') && w.includes('-t %4')), 'reseed batch written for the alt pane');
    // The app's mouse re-enable now passes the withholder into the ring.
    const before = stack.server.head;
    fake.stdout.push(octal('%4', '\x1b[?1000h\x1b[?1006h'));
    await waitUntil(() => stack.server.head > before, 'alt mouse enable reached the ring');
    const ring = Buffer.from(stack.server.ring.read(before, stack.server.head - before)!).toString('latin1');
    expect(ring).toContain('\x1b[?1000h\x1b[?1006h');
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_sync_alt_leaves_a_main_screen_pane_and_a_bad_reply_alone', async () => {
  for (const reply of ['%4 0', 'garbage']) {
    const runDir = mkdtempSync(join(tmpdir(), 'kbt-alt-'));
    const fake = new FakeSpawn();
    const stack = createTapStack({
      session: 'altsync002',
      runDir,
      harness: 'claude',
      cols: 80,
      rows: 24,
      epoch: 'a'.repeat(32),
      spawn: fake.fn,
      quiesceMs: 0,
      joinWaitMs: 2000,
    });
    const starting = stack.start();
    fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
    fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
    fake.stdout.push(SUBSCRIBED);
    await starting;
    try {
      const sync = stack.syncAlt();
      fake.stdout.push(`%begin 1000 2 1\n${reply}\n%end 1000 2 1\n`);
      await sync;
      expect(stack.server.withholder.alt).toBe(false);
      expect(fake.writes.some((w) => w.includes('capture-pane'))).toBe(false);
    } finally {
      stack.stop();
      rmSync(runDir, { recursive: true, force: true });
    }
  }
});

test('seam_sync_grid_retries_a_null_reply_and_adopts_the_next_real_size', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'gridretry1',
    runDir,
    harness: 'claude',
    cols: 120,
    rows: 40,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
    gridRetryMs: 0,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    const sync = stack.syncGrid();
    fake.stdout.push('%begin 1000 2 1\n%end 1000 2 1\n');
    await waitUntil(() => fake.writes.filter((w) => w.startsWith('display-message')).length >= 2, 'second query');
    fake.stdout.push('%begin 1000 3 1\n201 48\n%end 1000 3 1\n');
    await sync;
    expect(stack.twin.cols).toBe(201);
    expect(stack.twin.rows).toBe(48);
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_sync_grid_gives_up_after_bounded_attempts_with_one_stderr_line_and_never_throws', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'gridgiveup',
    runDir,
    harness: 'claude',
    cols: 120,
    rows: 40,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
    gridRetryMs: 0,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  const logged: string[] = [];
  const realError = console.error;
  console.error = (...a: unknown[]) => {
    logged.push(a.join(' '));
  };
  try {
    const sync = stack.syncGrid();
    for (let n = 1; n <= 5; n++) {
      await waitUntil(() => fake.writes.filter((w) => w.startsWith('display-message')).length >= n, `query ${n}`);
      fake.stdout.push(`%begin 1000 ${n + 1} 1\nnot-a-size\n%end 1000 ${n + 1} 1\n`);
    }
    await sync;
    expect(fake.writes.filter((w) => w.startsWith('display-message')).length).toBe(5);
    expect(logged.length).toBe(1);
    expect(logged[0]).toContain('gridgiveup');
    expect(stack.twin.cols).toBe(120);
  } finally {
    console.error = realError;
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_a_grid_change_on_an_idle_pane_reaches_a_caught_up_live_viewer_without_any_output', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'grididle01',
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;

  try {
    const cap = capture();
    const sock = await openViewer(stack.server.sockPath, cap);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"seed"')), 'seed');
    // tmux announces a take-size and NOTHING else: the pane prints no byte.
    fake.stdout.push('%layout-change @0 a9fd,201x48,0,0,0 a9fd,201x48,0,0,0 *\n');
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"resize"')), 'resize marker with no output');
    const resize = JSON.parse(cap.texts.find((t) => t.includes('"t":"resize"'))!) as Record<string, unknown>;
    expect(resize['cols']).toBe(201);
    expect(resize['rows']).toBe(48);
    expect(stack.server.head).toBe(0);
    sock.destroy();
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

test('seam_sync_grid_drops_a_reply_older_than_a_layout_change_that_landed_while_it_was_in_flight', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-grid-'));
  const fake = new FakeSpawn();
  const stack = createTapStack({
    session: 'gridstale1',
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  try {
    const sync = stack.syncGrid();
    expect(fake.writes[fake.writes.length - 1]).toBe("display-message -p '#{window_width} #{window_height}'\n");
    // A take-size lands while the query is in flight ...
    fake.stdout.push('%layout-change @0 a9fd,201x48,0,0,0 a9fd,201x48,0,0,0 *\n');
    await waitUntil(() => stack.twin.cols === 201, 'layout applied');
    // ... then the OLDER answer arrives. It must not win.
    fake.stdout.push('%begin 1000 2 1\n100 30\n%end 1000 2 1\n');
    await sync;
    await new Promise<void>((r) => setTimeout(r, 50));
    expect(stack.twin.cols).toBe(201);
    expect(stack.twin.rows).toBe(48);
  } finally {
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------
// The program's end: one exit frame, and what a lost control client is not
// ---------------------------------------------------------------------------

const report = (value: string): string => `%subscription-changed kb-panes $0 - - - : ${value}\n`;

interface ExitText {
  t: 'exit';
  seq: number;
  code: number | null;
  offset: number;
}
const exitsOf = (cap: Captured): ExitText[] => cap.texts.filter((t) => t.includes('"t":"exit"')).map((t) => JSON.parse(t) as ExitText);

/** A started stack with one live viewer, and `settle`: resolves once every
 * line pushed before it was handled. */
async function endStack(session: string, run: (h: { fake: FakeSpawn; stack: ReturnType<typeof createTapStack>; cap: Captured; lost: string[]; settle(): Promise<void> }) => Promise<void>): Promise<void> {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt-end-'));
  const fake = new FakeSpawn();
  const lost: string[] = [];
  const stack = createTapStack({
    session,
    runDir,
    harness: 'claude',
    cols: 80,
    rows: 24,
    epoch: 'a'.repeat(32),
    spawn: fake.fn,
    quiesceMs: 0,
    joinWaitMs: 2000,
    onClientLost: (reason) => lost.push(reason),
  });
  const starting = stack.start();
  fake.stdout.push('%begin 1000 0 0\n%end 1000 0 0\n');
  fake.stdout.push('%begin 1000 1 1\n%end 1000 1 1\n');
  fake.stdout.push(SUBSCRIBED);
  await starting;
  const cap = capture();
  const socket = await openViewer(stack.server.sockPath, cap);
  await waitUntil(() => cap.texts.some((t) => t.includes('"t":"seed"')), 'seed');
  let n = 0;
  const settle = async (): Promise<void> => {
    // A resize marker is delivered in order behind anything already queued.
    const cols = 100 + n++;
    fake.stdout.push(`%layout-change @0 a9fd,${cols}x30,0,0,0 a9fd,${cols}x30,0,0,0 *\n`);
    await waitUntil(() => cap.texts.some((t) => t.includes('"t":"resize"') && t.includes(`"cols":${cols},`)), 'settled');
  };
  try {
    await run({ fake, stack, cap, lost, settle });
  } finally {
    socket.destroy();
    stack.stop();
    rmSync(runDir, { recursive: true, force: true });
  }
}

test('seam_a_dead_program_sends_one_exit_frame_with_its_code_after_its_last_bytes', async () => {
  await endStack('progend01', async ({ fake, stack, cap, settle }) => {
    fake.stdout.push(report('%0 0 ;') + octal('%0', 'bye') + report('%0 1 3;'));
    // Nothing follows on a dead pane: the frame must not wait for a byte.
    await waitUntil(() => exitsOf(cap).length > 0, 'exit frame with no further output');
    expect(Buffer.from(concat(cap.binaries)).toString('utf-8')).toContain('bye');
    expect(exitsOf(cap)).toEqual([{ t: 'exit', seq: 1, code: 3, offset: 3 }]);
    // The marker takes no room in the byte stream.
    expect(stack.server.head).toBe(3);
    // The report again, then the session removed: the end was already told.
    fake.stdout.push(report('%0 1 3;'));
    fake.stdout.push('%exit\n');
    await settle();
    expect(exitsOf(cap).length).toBe(1);
    // The screen stays readable for a viewer that joins later.
    const late = capture();
    const socket = await openViewer(stack.server.sockPath, late);
    await waitUntil(() => late.binaries.length > 0, 'late seed');
    expect(Buffer.from(concat(late.binaries)).toString('utf-8')).toContain('bye');
    socket.destroy();
  });
});

test('seam_a_program_ended_by_a_signal_sends_an_exit_frame_with_no_code', async () => {
  await endStack('progend02', async ({ fake, cap }) => {
    fake.stdout.push(report('%0 1 ;'));
    await waitUntil(() => exitsOf(cap).length > 0, 'exit frame');
    expect(exitsOf(cap)[0]?.code).toBeNull();
  });
});

test('seam_a_respawned_program_arms_the_exit_frame_again', async () => {
  await endStack('progend03', async ({ fake, cap, settle }) => {
    fake.stdout.push(report('%0 1 3;') + report('%0 0 ;'));
    await settle();
    expect(exitsOf(cap).map((e) => e.code)).toEqual([3]);
    fake.stdout.push(report('%0 1 4;'));
    await settle();
    expect(exitsOf(cap).map((e) => e.code)).toEqual([3, 4]);
  });
});

test('seam_a_viewer_still_waiting_when_the_program_runs_again_gets_the_live_screen_and_no_exit_frame', async () => {
  await endStack('progend07', async ({ fake, stack }) => {
    // Half an escape sequence, held by the stripper: the join has to wait.
    fake.stdout.push(octal('%0', 'hi\x1b['));
    await waitUntil(() => stack.server.head > 0, 'first bytes');
    const waiting = capture();
    const socket = await openViewer(stack.server.sockPath, waiting);
    await waitUntil(() => stack.server.pendingJoinCount === 1, 'the join waits');
    fake.stdout.push(report('%0 1 3;') + report('%0 0 ;') + octal('%0', '1mX'));
    await waitUntil(() => waiting.texts.some((t) => t.includes('"t":"seed"')), 'seed');
    // The end was recorded, and a later marker shows nothing is on its way.
    expect(stack.server.ring.lastMarkerSeq).toBe(1);
    stack.setGrid(90, 25);
    await waitUntil(() => waiting.texts.some((t) => t.includes('"t":"resize"')), 'resize');
    expect(exitsOf(waiting)).toEqual([]);
    socket.destroy();
  });
});

test('seam_a_pane_that_dies_beside_a_live_one_sends_no_exit_frame', async () => {
  await endStack('progend04', async ({ fake, cap, settle }) => {
    fake.stdout.push(report('%0 0 ;%1 0 ;') + report('%0 0 ;%1 1 6;'));
    await settle();
    expect(exitsOf(cap)).toEqual([]);
    fake.stdout.push(report('%0 1 5;%1 1 6;'));
    await settle();
    expect(exitsOf(cap).map((e) => e.code)).toEqual([5]);
  });
});

test('seam_a_killed_session_sends_an_exit_frame_on_an_idle_pane', async () => {
  await endStack('progend05', async ({ fake, cap, lost }) => {
    fake.stdout.push('%exit\n');
    await waitUntil(() => exitsOf(cap).length > 0, 'exit frame');
    expect(exitsOf(cap)[0]?.code).toBeNull();
    expect(lost).toEqual([]);
  });
});

test('seam_a_control_client_tmux_dropped_is_no_end_of_the_program', async () => {
  await endStack('progend06', async ({ fake, cap, lost, settle }) => {
    fake.stdout.push(octal('%0', 'still running') + '%exit too far behind\n');
    await waitUntil(() => lost.length > 0, 'client reported lost');
    expect(lost).toEqual(['too far behind']);
    await settle();
    expect(exitsOf(cap)).toEqual([]);
  });
});
