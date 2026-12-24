// Viewer fan-out, atomic join, ResumeFrom (T7 test 3). A controllable mock
// transport plus a fake clock; only the tap.sock mode test touches the fs.
// Async completion is awaited as an observable condition (hello/error
// frames), never as a fixed sleep: the only wall-clock time in this file is
// the polling interval inside waitUntil, which bounds how long a genuinely
// failing condition can hide before it throws.
import { test, expect } from 'bun:test';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { connect } from 'node:net';
import { RefViewer } from '../src/client_ref.ts';
import { makeTwin, type Twin } from '../src/twin.ts';
import { DEFAULT_JOIN_WAIT_MS, SYNC_STALL_MS, TapServer, type Connection, type Transport } from '../src/viewers.ts';
import { EnvelopeDecoder, decodeBinaryFrame, decodeTextFrame, encodeBinaryFrame, encodeControlMessage, encodeEnvelope, ENV_CONTROL, ENV_TEXT, MAX_ENVELOPE_LEN, parseS2C, wrapS2C, type ServerFrame } from '../src/wire.ts';

const E = '\x1b';
const enc = (s: string) => new TextEncoder().encode(s);
const sha = (buf: Uint8Array) => createHash('sha256').update(Buffer.from(buf)).digest('hex');

class MockTransport implements Transport {
  written: Uint8Array[] = [];
  closed = false;
  private drainCbs: (() => void)[] = [];
  private closeCbs: (() => void)[] = [];
  alwaysBlock = false;
  /** Return false for the next N writes (bytes still handed off, as Node). */
  blockNextWrites = 0;

  write(bytes: Uint8Array): boolean {
    this.written.push(bytes);
    if (this.alwaysBlock) return false;
    if (this.blockNextWrites > 0) {
      this.blockNextWrites--;
      return false;
    }
    return true;
  }
  close(): void {
    this.closed = true;
  }
  onDrain(cb: () => void): void {
    this.drainCbs.push(cb);
  }
  onClose(cb: () => void): void {
    this.closeCbs.push(cb);
  }
  drain(): void {
    for (const cb of this.drainCbs) cb();
  }
  /** Drain until a drain brings nothing new. */
  drainAll(): void {
    for (;;) {
      const before = this.written.length;
      this.drain();
      if (this.written.length === before) return;
    }
  }
  /** The peer went away. */
  disconnect(): void {
    for (const cb of this.closeCbs) cb();
  }
  clear(): void {
    this.written = [];
  }
}

interface S2CFrame {
  id: string;
  kind: number;
  text?: ServerFrame;
  binary?: { offset: number; payload: Uint8Array };
}

function collect(t: MockTransport): S2CFrame[] {
  const dec = new EnvelopeDecoder();
  const all = new Uint8Array(t.written.reduce((a, b) => a + b.length, 0));
  let o = 0;
  for (const part of t.written) {
    all.set(part, o);
    o += part.length;
  }
  const out: S2CFrame[] = [];
  for (const env of dec.push(all)) {
    const idLen = env.body[0];
    const id = Buffer.from(env.body.subarray(1, 1 + idLen)).toString('utf-8');
    const frame = env.body.subarray(1 + idLen);
    if (env.kind === ENV_TEXT) {
      const text = Buffer.from(frame).toString('utf-8');
      const decoded = decodeTextFrame(text);
      out.push({ id, kind: env.kind, text: decoded.kind === 'known' ? (decoded.frame as ServerFrame) : undefined });
    } else {
      out.push({ id, kind: env.kind, binary: decodeBinaryFrame(frame) });
    }
  }
  return out;
}

function openViewer(server: TapServer, t: MockTransport, id: string, profile: 'desktop' | 'phone' = 'desktop', resume: { offset: number; mseq: number; epoch: string } | null = null, history?: number) {
  const conn = server.attachTransport(t);
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-open', viewer: id, profile, resume, history }))));
  return conn;
}

function fakeClock(start = 1_000_000) {
  let now = start;
  return {
    now: () => now,
    advance: (ms: number) => {
      now += ms;
    },
  };
}

/** Await an observable condition (frames landed, joins counted), not a guess. */
async function waitUntil(cond: () => boolean, what: string, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!cond()) {
    if (Date.now() > deadline) throw new Error(`waitUntil timeout: ${what}`);
    await Bun.sleep(5);
  }
}

const kinds = (t: MockTransport): string[] => collect(t).map((f) => (f.text?.t ?? 'binary'));

test('viewers_join_order_hello_profile_imagedef_seed_stream', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'join00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => enc('SEED-BYTES') });
  const t = new MockTransport();
  server.feed([{ kind: 'bytes', data: enc('hello world') }]);
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join frames');
  const frames = collect(t);
  expect(kinds(t).slice(0, 4)).toEqual(['hello', 'profile', 'seed', 'binary']);
  expect(frames[0].text).toMatchObject({ t: 'hello', proto: 'kb-term/1', session: 'join00001', epoch: 'e'.repeat(32), harness: 'omp' });
  expect(frames[1].text).toMatchObject({ t: 'profile', scrollback: 50000 });
  const seed = frames[2].text as Extract<ServerFrame, { t: 'seed' }>;
  expect(seed.offset).toBe(11);
  expect(seed.len).toBe(10);
  expect(frames[3].binary?.offset).toBe(11);
  expect(frames[3].binary?.payload).toEqual(enc('SEED-BYTES'));
  await server.close();
  twin.dispose();
});

test('viewers_hello_names_the_viewer_it_was_written_for', async () => {
  // The phone panel names this id on its REST input calls so the tap can tell which device
  // typed (an OSC 52 write is released only to a recent typer). Two viewers on one tap each
  // get THEIR OWN id, never the other's.
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'hvid00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t1 = new MockTransport();
  const t2 = new MockTransport();
  openViewer(server, t1, 'v1');
  openViewer(server, t2, 'v2');
  await waitUntil(() => kinds(t1).includes('seed') && kinds(t2).includes('seed'), 'both joins land');
  for (const [t, id] of [[t1, 'v1'], [t2, 'v2']] as const) {
    const hello = collect(t).find((f) => f.text?.t === 'hello')?.text as Extract<ServerFrame, { t: 'hello' }>;
    expect(hello.viewer).toBe(id);
  }
  await server.close();
  twin.dispose();
});

test('viewers_atomic_join_no_loss_no_duplicate', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'atom00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t1 = new MockTransport();
  const t2 = new MockTransport();
  server.feed([{ kind: 'bytes', data: enc('AAAA') }]);
  // Synchronized output on: both joins queue concurrently behind quiescence.
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026h`) }]);
  openViewer(server, t1, 'v1');
  openViewer(server, t2, 'v2');
  await waitUntil(() => server.withholder.syncOn, 'sync on');
  expect(kinds(t1).includes('hello')).toBe(false);
  expect(kinds(t2).includes('hello')).toBe(false);
  const preX = server.head;
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026l`) }]);
  await waitUntil(() => kinds(t1).includes('seed') && kinds(t2).includes('seed'), 'both joins land');
  const X = preX + enc(`${E}[?2026l`).length;
  for (const t of [t1, t2]) {
    const seed = collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
    expect(seed.offset).toBe(X);
    expect(seed.len).toBe(0);
  }
  // Push immediately after the joins return: both viewers see BBBB exactly
  // once at X, and no pre-X byte is replayed as live data.
  server.feed([{ kind: 'bytes', data: enc('BBBB') }]);
  for (const t of [t1, t2]) {
    const binaries = collect(t).filter((f) => f.binary);
    expect(binaries.length).toBe(1);
    expect(binaries[0].binary?.offset).toBe(X);
    expect(Buffer.from(binaries[0].binary!.payload).toString('utf-8')).toBe('BBBB');
  }
  await server.close();
  twin.dispose();
});

test('viewers_join_waits_inside_synchronized_frame_then_gets_post_frame_head', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'sync00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026h`) }]);
  openViewer(server, t, 'v1');
  await waitUntil(() => server.withholder.syncOn, 'sync on');
  // While synchronized output is on, requestJoin cannot break its loop, so
  // no frame may have escaped (the only way a hello could exist is the
  // join loop exiting, which requires !syncOn).
  expect(kinds(t).includes('hello')).toBe(false);
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026lFRAME`) }]);
  await waitUntil(() => kinds(t).includes('seed'), 'post-frame join');
  const seed = collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  expect(seed.offset).toBe(8 + 8 + 5);
  await server.close();
  twin.dispose();
});

test('viewers_degraded_join_when_never_quiet_and_busy_when_sync_stuck', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const noisy = new TapServer({ session: 'degr00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 5000, joinWaitMs: 80, makeSeed: () => new Uint8Array(0) });
  const t1 = new MockTransport();
  noisy.feed([{ kind: 'bytes', data: enc('x') }]);
  openViewer(noisy, t1, 'v1');
  // The fake clock never moves on its own: advance past joinWaitMs so the
  // join loop's deadline fires and the join lands degraded (100 ms of
  // quiet still fails the 5000 ms quiesce window).
  clock.advance(100);
  await waitUntil(() => noisy.stats.joins >= 1, 'degraded join lands');
  expect(noisy.stats.degradedJoins).toBe(1);
  await noisy.close();

  const clock2 = fakeClock();
  const stuck = new TapServer({ session: 'busy00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock2.now, quiesceMs: 0, joinWaitMs: 80, makeSeed: () => new Uint8Array(0) });
  const t2 = new MockTransport();
  stuck.feed([{ kind: 'bytes', data: enc(`${E}[?2026h`) }]);
  openViewer(stuck, t2, 'v1');
  // Same fake-clock deadline discipline as the degraded case above.
  clock2.advance(100);
  await waitUntil(() => collect(t2).some((f) => f.text?.t === 'error' && f.text.code === 'busy'), 'busy error');
  expect(stuck.viewerCount).toBe(0);
  await stuck.close();
  twin.dispose();
});

test('viewers_over_8mib_behind_dropped_with_too_far_behind_then_rejoin', async () => {
  const clock = fakeClock();
  // Structural twin stub: feed is instant, serialize empty. joinNow needs a
  // non-null twin plus an injected makeSeed, which this supplies.
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'lag000002', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  t.alwaysBlock = true;
  openViewer(server, t, 'v1');
  await waitUntil(() => server.stats.joins >= 1, 'initial join');
  t.clear();
  server.feed([{ kind: 'bytes', data: new Uint8Array(9 * 1024 * 1024).fill(0x61) }]);
  expect(server.viewerCount).toBe(0);
  const frames = collect(t);
  expect(frames.some((f) => f.text?.t === 'error' && f.text.code === 'too-far-behind')).toBe(true);
  // The error is the last frame, then the socket ends: a dropped viewer on an
  // open socket would look like a terminal that went silent.
  expect(frames.at(-1)?.text?.t).toBe('error');
  expect(t.closed).toBe(true);
  t.alwaysBlock = false;
  t.clear();
  openViewer(server, t, 'v2');
  await waitUntil(() => server.stats.joins >= 2, 'rejoin');
  expect(server.viewerCount).toBe(1);
  expect(kinds(t).includes('hello')).toBe(true);
  await server.close();
});

test('viewers_imagedef_seq0_precedes_seed_with_refviewer_seed_framing', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const seedText = 'SEED!';
  const server = new TapServer({ session: 'img000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => enc(seedText) });
  const t = new MockTransport();
  const digest = sha(enc('fakepng'));
  server.feed([
    { kind: 'bytes', data: enc('AA') },
    { kind: 'imagedef', def: { id: 3, gen: 1, sha256: digest, mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } },
    { kind: 'bytes', data: enc('BB') },
    { kind: 'gfxreset', gen: 2 },
    { kind: 'bytes', data: enc('CC') },
  ]);
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join with imagedef');
  const frames = collect(t);
  const kindsList = frames.map((f) => (f.text?.t ?? 'binary'));
  const imgIdx = kindsList.indexOf('imagedef');
  const seedIdx = kindsList.indexOf('seed');
  expect(imgIdx).toBeGreaterThanOrEqual(0);
  expect(imgIdx).toBeLessThan(seedIdx);
  expect(frames[imgIdx].text).toMatchObject({ t: 'imagedef', seq: 0, id: 3, gen: 1 });
  const ref = new RefViewer({ epoch: 'e'.repeat(32) });
  for (const f of frames) {
    if (f.text !== undefined) ref.onText(JSON.stringify(f.text));
    if (f.binary !== undefined) ref.onBinary(encodeBinaryFrame(f.binary.offset, f.binary.payload));
  }
  expect(ref.closed).toBe(false);
  const ref2 = new RefViewer({ epoch: 'e'.repeat(32) });
  ref2.onText('{"t":"seed","offset":1000,"len":4}');
  ref2.onBinary(encodeBinaryFrame(1000, enc('ABCDE')));
  expect(ref2.closed).toBe(true);
  expect(ref2.badFrame).toContain('straddle');
  const ref3 = new RefViewer({ epoch: 'e'.repeat(32) });
  ref3.onText('{"t":"seed","offset":1000,"len":4}');
  ref3.onBinary(encodeBinaryFrame(1000, enc('ABCD')));
  expect(ref3.closed).toBe(false);
  expect(ref3.applied).toBe(1000);
  await server.close();
  twin.dispose();
});

test('viewers_resume_decision_table_rows', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'res000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  server.feed([{ kind: 'bytes', data: enc('0123456789') }]);
  // Row: epoch mismatch -> silent downgrade to full join (seed, no error).
  {
    const t = new MockTransport();
    openViewer(server, t, 'mismatch', 'desktop', { offset: 0, mseq: 0, epoch: 'f'.repeat(32) });
    await waitUntil(() => kinds(t).includes('seed'), 'mismatch full join');
    expect(kinds(t)).not.toContain('error');
  }
  // Row: offset ahead -> error{offset-ahead} then full join.
  {
    const t = new MockTransport();
    openViewer(server, t, 'ahead', 'desktop', { offset: 999, mseq: 0, epoch: 'e'.repeat(32) });
    await waitUntil(() => kinds(t).includes('seed'), 'ahead full join');
    expect(kinds(t)).toContain('error');
    const err = collect(t).find((f) => f.text?.t === 'error')?.text as Extract<ServerFrame, { t: 'error' }>;
    expect(err.code).toBe('offset-ahead');
  }
  // Row: in range -> hello only (no profile/seed), replay from offset.
  {
    const t = new MockTransport();
    openViewer(server, t, 'inrange', 'desktop', { offset: 4, mseq: 0, epoch: 'e'.repeat(32) });
    await waitUntil(() => kinds(t).includes('binary'), 'in-range replay');
    const frames = collect(t);
    expect(frames.map((f) => (f.text?.t ?? 'binary'))).toEqual(['hello', 'binary']);
    expect(frames[1].binary?.offset).toBe(4);
    expect(frames[1].binary?.payload).toEqual(enc('456789'));
  }
  await server.close();
  twin.dispose();
});

test('viewers_full_join_when_resume_beyond_8mib_lag', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'res000002', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  server.feed([{ kind: 'bytes', data: new Uint8Array(40 * 1024 * 1024).fill(0x62) }]);
  const t = new MockTransport();
  openViewer(server, t, 'old', 'desktop', { offset: 0, mseq: 0, epoch: 'e'.repeat(32) });
  await waitUntil(() => kinds(t).includes('seed'), 'full join');
  expect(kinds(t)).not.toContain('error');
  await server.close();
});

test('viewers_clipboard_only_to_recently_typed_viewers', async () => {
  const clock = fakeClock(1_000_000);
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'clip00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('hello'), 'clipboard viewer join');
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'typed', viewer: 'v1' }))));
  t.clear();
  clock.advance(9900);
  server.feed([{ kind: 'bytes', data: enc(`${E}]52;c;aGk=\x07`) }]);
  const got1 = collect(t).filter((f) => f.text?.t === 'clipboard');
  expect(got1.length).toBe(1);
  expect(got1[0].text).toMatchObject({ t: 'clipboard', data_b64: 'aGk=' });
  t.clear();
  clock.advance(300);
  server.feed([{ kind: 'bytes', data: enc(`${E}]52;c;aGk=\x07`) }]);
  const got2 = collect(t).filter((f) => f.text?.t === 'clipboard');
  expect(got2.length).toBe(0);
  await server.close();
  twin.dispose();
});

test('viewers_tap_sock_mode_0600', async () => {
  const twin = makeTwin(120, 40);
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-'));
  const server = new TapServer({ session: 'sock00001', harness: 'omp', epoch: 'e'.repeat(32), twin, runDir, testMode: true });
  await server.listen();
  try {
    expect(statSync(server.sockPath).mode & 0o777).toBe(0o600);
  } finally {
    await server.close();
    twin.dispose();
  }
});

test('viewers_stats_counters_answer_in_test_mode', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'stat00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), testMode: true });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('hello'), 'stats viewer join');
  t.clear();
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc('{"t":"stats"}')));
  const dec = new EnvelopeDecoder();
  const all = new Uint8Array(t.written.reduce((a, b) => a + b.length, 0));
  let o = 0;
  for (const part of t.written) {
    all.set(part, o);
    o += part.length;
  }
  const envs = dec.push(all);
  expect(envs.length).toBe(1);
  expect(Buffer.from(envs[0].body).toString('utf-8')).toBe('{"t":"stats","joins":1,"degradedJoins":0,"viewers":1}');
  await server.close();
  twin.dispose();
});

test('viewers_seed_from_real_twin_omits_withheld_mouse_enable', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  // Default seed maker (real serialize): the test pins that the twin is fed
  // the post-withhold stream (brief rule 7).
  const server = new TapServer({ session: 'seed00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000 });
  const t = new MockTransport();
  server.feed([{ kind: 'bytes', data: enc(`${E}[?1000hX${E}[?1000l`) }]);
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join with real twin');
  const frames = collect(t);
  const seedPayload = Buffer.concat(frames.filter((f) => f.binary).map((f) => Buffer.from(f.binary!.payload)));
  expect(seedPayload.includes(Buffer.from('?1000h'))).toBe(false);
  expect(seedPayload.includes(Buffer.from('X'))).toBe(true);
  const ringBack = server.ring.read(0, server.head);
  expect(ringBack).not.toBeNull();
  expect(Buffer.from(ringBack!).includes(Buffer.from('?1000h'))).toBe(false);
  await server.close();
  twin.dispose();
});

test('viewers_resume_replays_marker_before_resume_offset', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'mrk000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  server.feed([{ kind: 'bytes', data: enc('0123456789') }]);
  const digest = sha(enc('fakepng'));
  server.feed([{ kind: 'imagedef', def: { id: 5, gen: 1, sha256: digest, mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } }]);
  server.feed([{ kind: 'bytes', data: enc('abcdefghij') }]);
  // The marker's offset is 10; resume from 15 with mseq 0: the viewer never
  // applied the marker, so replay must still deliver it exactly once.
  const t = new MockTransport();
  openViewer(server, t, 'v1', 'desktop', { offset: 15, mseq: 0, epoch: 'e'.repeat(32) });
  await waitUntil(() => kinds(t).includes('binary'), 'resume replay');
  const frames = collect(t);
  expect(frames.map((f) => (f.text?.t ?? 'binary'))).toEqual(['hello', 'imagedef', 'binary']);
  const markers = frames.filter((f) => f.text?.t === 'imagedef');
  expect(markers.length).toBe(1);
  expect(markers[0].text).toMatchObject({ t: 'imagedef', seq: 1, id: 5 });
  expect(frames[2].binary?.offset).toBe(15);
  expect(Buffer.from(frames[2].binary!.payload).toString('utf-8')).toBe('fghij');
  await server.close();
  twin.dispose();
});

test('viewers_twin_feed_survives_chunk_larger_than_ring_cap', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'big000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, ringCap: 64 * 1024 });
  const chunk = new Uint8Array(200 * 1024).fill(0x61);
  server.feed([{ kind: 'bytes', data: chunk }]);
  expect(server.head).toBe(chunk.length);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  // The seed arriving at all proves twinOffset drained to head; its content
  // proves the twin parsed the whole chunk (a ring re-read of the aged-out
  // start would have fed it nothing).
  await waitUntil(() => kinds(t).includes('seed'), 'join after oversize chunk');
  const seedPayload = Buffer.concat(collect(t).filter((f) => f.binary).map((f) => Buffer.from(f.binary!.payload)));
  expect(seedPayload.includes(Buffer.from('a'))).toBe(true);
  await server.close();
  twin.dispose();
});

test('viewers_join_emits_only_latest_image_gen_per_id', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'gen000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const digest = sha(enc('fakepng'));
  server.feed([
    { kind: 'imagedef', def: { id: 3, gen: 1, sha256: digest, mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } },
    { kind: 'imagedef', def: { id: 3, gen: 2, sha256: digest, mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } },
    { kind: 'imagedef', def: { id: 4, gen: 1, sha256: digest, mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } },
  ]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join with imagedefs');
  const imgDefs = collect(t).filter((f) => f.text?.t === 'imagedef').map((f) => f.text as Extract<ServerFrame, { t: 'imagedef' }>);
  expect(imgDefs.length).toBe(2);
  expect(imgDefs.map((d) => `${d.id}:${d.gen}`)).toEqual(['3:2', '4:1']);
  expect(imgDefs.every((d) => d.seq === 0)).toBe(true);
  await server.close();
  twin.dispose();
});

test('viewers_bad_frames_close_only_the_offending_connection', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'bad000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  server.feed([{ kind: 'bytes', data: enc('0123456789') }]);
  const good = new MockTransport();
  openViewer(server, good, 'good');
  await waitUntil(() => kinds(good).includes('hello'), 'good viewer join');
  good.clear();
  // Oversize envelope header (claimed length MAX_ENVELOPE_LEN + 1) closes its connection.
  const evil = new MockTransport();
  const evilConn = server.attachTransport(evil);
  const hdr = new Uint8Array(4);
  new DataView(hdr.buffer).setUint32(0, MAX_ENVELOPE_LEN + 1);
  server.feedTransport(evilConn, hdr);
  expect(evil.closed).toBe(true);
  // resumefrom with a string offset (never park a viewer at NaN).
  const evil2 = new MockTransport();
  const evil2Conn = server.attachTransport(evil2);
  server.feedTransport(evil2Conn, encodeEnvelope(ENV_CONTROL, enc(`{"t":"viewer-open","viewer":"evil","profile":"desktop","resume":{"offset":"abc","mseq":0,"epoch":"${'e'.repeat(32)}"}}`)));
  expect(evil2.closed).toBe(true);
  // Viewer id longer than 255 bytes (never leave a zombie joining viewer).
  const evil3 = new MockTransport();
  const evil3Conn = server.attachTransport(evil3);
  server.feedTransport(evil3Conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-open', viewer: 'x'.repeat(300), profile: 'desktop', resume: null }))));
  expect(evil3.closed).toBe(true);
  expect(server.viewerCount).toBe(1);
  // The healthy connection still receives live bytes.
  server.feed([{ kind: 'bytes', data: enc('Z') }]);
  const got = collect(good).filter((f) => f.binary);
  expect(got.length).toBe(1);
  expect(Buffer.from(got[0].binary!.payload).toString('utf-8')).toBe('Z');
  expect(good.closed).toBe(false);
  await server.close();
  twin.dispose();
});

test('viewers_second_local_listen_on_live_socket_refuses', async () => {
  const runDir = mkdtempSync(join(tmpdir(), 'kbt7-'));
  const twin = makeTwin(120, 40);
  const first = new TapServer({ session: 'live00001', harness: 'omp', epoch: 'e'.repeat(32), twin, runDir, testMode: true });
  await first.listen();
  try {
    const twin2 = makeTwin(120, 40);
    const second = new TapServer({ session: 'live00001', harness: 'omp', epoch: 'f'.repeat(32), twin: twin2, runDir, testMode: true });
    let refused = false;
    try {
      await second.listen();
    } catch {
      refused = true;
    }
    expect(refused).toBe(true);
    await second.close();
    twin2.dispose();
    // The socket still belongs to the first server: a real viewer-open over
    // it gets the first server's epoch in its hello.
    const socket = connect(first.sockPath);
    const dec = new EnvelopeDecoder();
    const hellos: string[] = [];
    socket.on('error', () => socket.destroy());
    socket.on('connect', () => {
      socket.write(encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-open', viewer: 'probe', profile: 'desktop', resume: null }))));
    });
    socket.on('data', (chunk: Buffer) => {
      for (const env of dec.push(new Uint8Array(chunk))) {
        if (env.kind !== ENV_TEXT) continue;
        const { frame } = parseS2C(env.body);
        const text = Buffer.from(frame).toString('utf-8');
        const decoded = decodeTextFrame(text);
        if (decoded.kind === 'known' && (decoded.frame as ServerFrame).t === 'hello') {
          hellos.push((decoded.frame as Extract<ServerFrame, { t: 'hello' }>).epoch);
        }
      }
    });
    await waitUntil(() => hellos.length > 0, 'hello from first server');
    socket.destroy();
    expect(hellos[0]).toBe('e'.repeat(32));
  } finally {
    await first.close();
    twin.dispose();
  }
});

test('viewers_clipboard_never_reaches_a_viewer_that_never_typed', async () => {
  const clock = fakeClock(0);
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'clip00002', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('hello'), 'clipboard viewer join');
  t.clear();
  server.feed([{ kind: 'bytes', data: enc(`${E}]52;c;aGk=\x07`) }]);
  expect(collect(t).filter((f) => f.text?.t === 'clipboard').length).toBe(0);
  await server.close();
  twin.dispose();
});

test('viewers_cumulative_accepted_writes_never_count_as_backlog', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'lag000003', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  // Non-blocking transport: every write returns true (accepted by the socket),
  // so no write may ever add to the connection backlog. 10 MiB of cumulative
  // stream output must not read as "8 MiB pending" and drop the viewer.
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => server.stats.joins >= 1, 'initial join');
  t.clear();
  const chunk = new Uint8Array(1024 * 1024).fill(0x62);
  for (let i = 0; i < 10; i++) server.feed([{ kind: 'bytes', data: chunk }]);
  expect(server.viewerCount).toBe(1);
  const frames = collect(t);
  expect(frames.some((f) => f.text?.t === 'error' && f.text.code === 'too-far-behind')).toBe(false);
  expect(frames.some((f) => f.binary !== undefined)).toBe(true);
  await server.close();
});

// A join still waiting on quiescence must not run when the viewer has gone
// away or become live in the meantime (one guard pins both cases). The
// interleave is deadline-driven, not sleep-driven: the fake clock freezes the
// quiescence deadline (the loop cannot expire it on its own), so the
// close/resume fed right after `pendingJoinCount` proves the join started is
// guaranteed in-flight regardless of wall-clock stalls, and advancing the
// clock past the deadline then lets the guard fire deterministically.
test('viewers_join_aborts_when_viewer_closes_during_quiescence_wait', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'join00001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 10_000, joinWaitMs: 200, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => server.pendingJoinCount === 1, 'join in flight');
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-close', viewer: 'v1' }))));
  clock.advance(1000); // past the join deadline; the guard must fire
  await waitUntil(() => server.pendingJoinCount === 0, 'join settled');
  expect(server.viewerCount).toBe(0);
  expect(server.stats.joins).toBe(0);
  expect(kinds(t)).toEqual([]);
  await server.close();
});

test('viewers_join_aborts_when_resume_makes_viewer_live_during_wait', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'join00002', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 10_000, joinWaitMs: 200, makeSeed: () => new Uint8Array(0) });
  server.feed([{ kind: 'bytes', data: enc('0123456789') }]);
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => server.pendingJoinCount === 1, 'join in flight');
  // A resumefrom for the same viewer converts it to 'live' (hello + replay).
  server.feedTransport(conn, encodeEnvelope(ENV_TEXT, wrapS2C('v1', enc('{"t":"resumefrom","offset":0,"mseq":0,"epoch":"' + 'e'.repeat(32) + '"}'))));
  await waitUntil(() => kinds(t).includes('hello'), 'resume hello');
  clock.advance(1000); // past the join deadline; the guard must fire
  await waitUntil(() => server.pendingJoinCount === 0, 'join settled');
  expect(server.stats.joins).toBe(0);
  expect(kinds(t).filter((k) => k === 'hello').length).toBe(1);
  expect(kinds(t)).not.toContain('profile');
  expect(kinds(t)).not.toContain('seed');
  await server.close();
});

test('viewers_viewer_open_without_resume_joins_fresh', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'vo000001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const conn = server.attachTransport(t);
  // No resume field at all: Rust decodes Option<ResumeInfo> as None, so this
  // is a fresh full join, not a bad-frame.
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc('{"t":"viewer-open","viewer":"v1","profile":"desktop"}')));
  await waitUntil(() => kinds(t).includes('seed'), 'join without resume');
  await server.close();
  twin.dispose();
});

// A `false` write has already been handed to the transport (Node semantics):
// serviceViewer must commit sentOffset before honouring the drain pause, or
// the same [sentOffset, sentOffset+len) range is written twice after drain.
test('viewers_backpressure_false_write_handed_off_not_duplicated', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'bp000001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join before backpressure');
  const seed = collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  const X = seed.offset;
  const stream = new Uint8Array(1000).fill(0x41);
  t.blockNextWrites = 1; // exactly one false write, then drain
  server.feed([{ kind: 'bytes', data: stream }]);
  expect(collect(t).filter((f) => f.binary).length).toBe(1); // handed off, not lost
  t.drain();
  const frames = collect(t);
  const binaries = frames.filter((f) => f.binary);
  expect(binaries.length).toBe(1); // drain must not rewrite the range
  expect(binaries[0].binary?.offset).toBe(X);
  expect(sha(binaries[0].binary!.payload)).toBe(sha(stream));
  const ref = new RefViewer({ epoch: 'e'.repeat(32) });
  for (const f of frames) {
    if (f.text !== undefined) ref.onText(JSON.stringify(f.text));
    if (f.binary !== undefined) ref.onBinary(encodeBinaryFrame(f.binary.offset, f.binary.payload));
  }
  expect(ref.closed).toBe(false);
  expect(ref.gaps).toBe(0);
  expect(ref.dupBytes).toBe(0);
  expect(ref.applied).toBe(X + stream.length);
  const recovered = Buffer.concat(ref.bytes.map((b) => Buffer.from(b)));
  expect(sha(recovered)).toBe(sha(stream));
  await server.close();
});

// The largest deliverable clipboard envelope (OSC 52 data just under the old
// 1 MiB envelope cap) must deliver without throwing: the withhold OSC 52
// budget is 1 MiB of base64 plus JSON/id overhead, so the envelope cap is
// 1 MiB + 512 on both codecs.
test('viewers_clipboard_near_osc52_cap_delivers_without_throwing', async () => {
  const clock = fakeClock(1_000_000);
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'clip00002', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('hello'), 'near-cap clipboard join');
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'typed', viewer: 'v1' }))));
  t.clear();
  // data_b64 within ~40 bytes of the old 1 MiB cap (still under the 1 MiB
  // OSC 52 budget): the old cap threw FrameError from feed() here.
  const dataB64 = 'A'.repeat(1_048_560);
  server.feed([{ kind: 'bytes', data: enc(`${E}]52;c;${dataB64}\x07`) }]);
  const got = collect(t).filter((f) => f.text?.t === 'clipboard');
  expect(got.length).toBe(1);
  expect((got[0].text as Extract<ServerFrame, { t: 'clipboard' }>).data_b64).toBe(dataB64);
  expect(encodeEnvelope(ENV_TEXT, wrapS2C('v1', enc(JSON.stringify(got[0].text)))).length).toBeLessThanOrEqual(MAX_ENVELOPE_LEN + 4);
  await server.close();
});

// Production parsing goes through wire.decodeTextFrame (deny_unknown_fields
// for client/control): an unknown field closes the offender, matching Rust.
test('viewers_unknown_fields_in_control_and_text_close_offender', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'unk000001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const evil = new MockTransport();
  const evilConn = server.attachTransport(evil);
  server.feedTransport(evilConn, encodeEnvelope(ENV_CONTROL, enc(`{"t":"viewer-open","viewer":"bad","profile":"desktop","resume":null,"mystery":1}`)));
  expect(evil.closed).toBe(true);
  expect(server.viewerCount).toBe(0);
  // Same for a C->S text resumefrom carrying trailing junk.
  const good = new MockTransport();
  openViewer(server, good, 'good');
  await waitUntil(() => kinds(good).includes('hello'), 'good join');
  const evil2 = new MockTransport();
  const evil2Conn = server.attachTransport(evil2);
  server.feedTransport(evil2Conn, encodeEnvelope(ENV_TEXT, wrapS2C('good', enc(`{"t":"resumefrom","offset":0,"mseq":0,"epoch":"${'e'.repeat(32)}","extra":1}`))));
  expect(evil2.closed).toBe(true);
  expect(good.closed).toBe(false);
  expect(server.viewerCount).toBe(1);
  await server.close();
});
// Twin never catches up (feed hangs or rejects): the join deadline must
// expire into error{busy} and close, with no join counted. Deleting the
// twinOffset/twinBroken arm of the deadline check would degrade this into
// a lossy join past what the twin parsed.
test('viewers_join_busy_when_twin_feed_hangs_or_rejects', async () => {
  for (const mode of ['hang', 'reject'] as const) {
    const clock = fakeClock();
    const stubTwin = {
      feed: mode === 'hang'
        ? () => new Promise<void>(() => {})
        : async () => { throw new Error('twin feed failed'); },
      serialize: { serialize: () => '' },
    } as unknown as Twin;
    const server = new TapServer({ session: 'stuck0001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 200, makeSeed: () => new Uint8Array(0) });
    const t = new MockTransport();
    server.feed([{ kind: 'bytes', data: enc('stuck') }]);
    openViewer(server, t, 'v1');
    clock.advance(1000); // past the join deadline
    await waitUntil(() => collect(t).some((f) => f.text?.t === 'error' && f.text.code === 'busy'), `busy error (${mode})`);
    expect(server.viewerCount).toBe(0);
    expect(server.stats.joins).toBe(0);
    expect(server.stats.degradedJoins).toBe(0);
    await server.close();
  }
});

// setTwinPaused gates every twin feed: while paused joins go busy, and
// once resumed the gated chunk feeds exactly once and joins land.
test('viewers_twin_pause_gate_busy_then_lands', async () => {
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'pause0001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 200, makeSeed: () => enc('SEED') });
  const t = new MockTransport();
  server.setTwinPaused(true);
  server.feed([{ kind: 'bytes', data: enc('PAUSED') }]);
  openViewer(server, t, 'v1');
  clock.advance(1000); // past the join deadline
  await waitUntil(() => collect(t).some((f) => f.text?.t === 'error' && f.text.code === 'busy'), 'busy while paused');
  expect(server.viewerCount).toBe(0);
  expect(server.stats.joins).toBe(0);
  server.setTwinPaused(false);
  const t2 = new MockTransport();
  openViewer(server, t2, 'v2');
  await waitUntil(() => kinds(t2).includes('seed'), 'join lands after resume');
  expect(server.stats.joins).toBe(1);
  const binaries = collect(t2).filter((f) => f.binary);
  expect(binaries.length).toBe(1);
  expect(Buffer.from(binaries[0].binary!.payload).toString('utf-8')).toBe('SEED');
  // A chunk enqueued BEFORE the pause but executed after it (same-tick
  // %output + %pause) is skipped by the chain: its bytes are the reseed
  // capture's responsibility. After the resume + chain drain, the twin
  // offset must resync to head or no join would ever land again.
  server.feed([{ kind: 'bytes', data: enc('LATE') }]);
  server.setTwinPaused(true);
  await server.drainTwinQueue();
  server.setTwinPaused(false);
  const t3 = new MockTransport();
  openViewer(server, t3, 'v3');
  await waitUntil(() => kinds(t3).includes('seed'), 'join after skip resync');
  expect(server.stats.joins).toBe(2);
  await server.close();
});

// Brief rule 4: the phone profile advertises the 20000-line scrollback.
test('viewers_phone_profile_carries_phone_scrollback', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  let seenScrollback = -1;
  const server = new TapServer({
    session: 'phon00001',
    harness: 'omp',
    epoch: 'e'.repeat(32),
    twin,
    now: clock.now,
    quiesceMs: 0,
    joinWaitMs: 5000,
    makeSeed: (_t: Twin, sb: number) => {
      seenScrollback = sb;
      return new Uint8Array(0);
    },
  });
  const t = new MockTransport();
  openViewer(server, t, 'pv', 'phone');
  await waitUntil(() => kinds(t).includes('seed'), 'phone join');
  const profile = collect(t).find((f) => f.text?.t === 'profile')?.text;
  expect(profile).toMatchObject({ t: 'profile', scrollback: 20000 });
  expect(seenScrollback).toBe(20000);
  await server.close();
  twin.dispose();
});

// Clipboard fan-out must be accounted under the 8 MiB drop budget: a
// blocked viewer that never drains would otherwise accumulate unbounded
// pending control bytes (head does not advance - the bytes are withheld).
test('viewers_blocked_viewer_dropped_on_clipboard_pending_overflow', async () => {
  const clock = fakeClock(1_000_000);
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'clip00001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('hello'), 'join before flood');
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'typed', viewer: 'v1' }))));
  t.alwaysBlock = true;
  t.clear();
  const dataB64 = 'A'.repeat(900_000);
  // Each clipboard frame is ~900 KiB of pending control bytes. The first
  // one is handed off to the (blocked) transport and shifted out; the
  // rest accumulate: 10 queued x ~900 KiB crosses the 8 MiB budget.
  for (let i = 0; i < 11 && server.viewerCount === 1; i++) {
    server.feed([{ kind: 'bytes', data: enc(`${E}]52;c;${dataB64}\x07`) }]);
  }
  expect(server.viewerCount).toBe(0);
  expect(collect(t).some((f) => f.text?.t === 'error' && f.text.code === 'too-far-behind')).toBe(true);
  await server.close();
});

// One epoch grammar across kb-server, kb-term and the tap: the shared golden
// table drives all three. A viewer-open whose resume epoch is outside the
// grammar closes its connection (bad-frame) and registers no viewer; one
// inside it is accepted (the connection stays open, the viewer registered).
test('viewers_resume_epoch_follows_the_shared_golden_grammar', async () => {
  const table = JSON.parse(readFileSync(join(import.meta.dir, '../../tests/fixtures/epoch-grammar.json'), 'utf-8')) as { accept: string[]; reject: string[]; runner_sentinel: string[] };
  expect(table.accept.length).toBeGreaterThanOrEqual(8);
  expect(table.reject.length).toBeGreaterThanOrEqual(8);
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'epoch0001', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  expect(table.runner_sentinel).toEqual(['']);
  let accepted = 0;
  for (const [i, epoch] of table.reject.entries()) {
    const t = new MockTransport();
    openViewer(server, t, `rej${i}`, 'desktop', { offset: 0, mseq: 0, epoch });
    expect(t.closed, `rejects ${JSON.stringify(epoch)}`).toBe(true);
  }
  expect(server.viewerCount).toBe(0);
  // The empty epoch is the runner's bare-resume marker: the tap accepts it
  // (kb-server and kb-term refuse it, see their tests).
  for (const [i, epoch] of [...table.accept, ...table.runner_sentinel].entries()) {
    const t = new MockTransport();
    openViewer(server, t, `acc${i}`, 'desktop', { offset: 0, mseq: 0, epoch });
    expect(t.closed, `accepts ${JSON.stringify(epoch)}`).toBe(false);
    accepted++;
  }
  expect(server.viewerCount).toBe(accepted);
  await server.close();
});

// The same golden table drives the C->S `resumefrom` text frame (the browser's
// own resume request), not only viewer-open's resume: the connection that
// carries a frame with an epoch outside the grammar is closed (bad-frame); one
// inside it (and the runner's empty sentinel) is accepted.
test('viewers_resumefrom_text_frame_epoch_follows_the_shared_golden_grammar', async () => {
  const table = JSON.parse(readFileSync(join(import.meta.dir, '../../tests/fixtures/epoch-grammar.json'), 'utf-8')) as { accept: string[]; reject: string[]; runner_sentinel: string[] };
  expect(table.reject.length).toBeGreaterThanOrEqual(8);
  const clock = fakeClock();
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'epoch0002', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const good = new MockTransport();
  openViewer(server, good, 'good');
  await waitUntil(() => kinds(good).includes('hello'), 'good join');
  const send = (epoch: string): MockTransport => {
    const t = new MockTransport();
    const conn = server.attachTransport(t);
    const frame = JSON.stringify({ t: 'resumefrom', offset: 0, mseq: 0, epoch });
    server.feedTransport(conn, encodeEnvelope(ENV_TEXT, wrapS2C('good', enc(frame))));
    return t;
  };
  for (const epoch of table.reject) {
    expect(send(epoch).closed, `rejects ${JSON.stringify(epoch)}`).toBe(true);
  }
  for (const epoch of [...table.accept, ...table.runner_sentinel]) {
    expect(send(epoch).closed, `accepts ${JSON.stringify(epoch)}`).toBe(false);
  }
  expect(good.closed).toBe(false);
  await server.close();
});

test('viewers_ping_is_answered_with_a_pong_to_that_viewer_only_and_hello_advertises_it', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'pong00001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t1 = new MockTransport();
  const t2 = new MockTransport();
  const c1 = openViewer(server, t1, 'v1');
  openViewer(server, t2, 'v2');
  await waitUntil(() => kinds(t1).includes('seed') && kinds(t2).includes('seed'), 'both joins land');
  for (const t of [t1, t2]) {
    const hello = collect(t).find((f) => f.text?.t === 'hello')?.text as Extract<ServerFrame, { t: 'hello' }>;
    expect(hello.pong).toBe(true);
  }
  t1.clear();
  t2.clear();
  server.feedTransport(c1, encodeEnvelope(ENV_TEXT, wrapS2C('v1', enc('{"t":"ping"}'))));
  const got1 = collect(t1);
  expect(got1.map((f) => f.text?.t)).toEqual(['pong']);
  expect(got1[0].id).toBe('v1');
  expect(collect(t2)).toEqual([]);
  await server.close();
  twin.dispose();
});

test('viewers_ping_from_an_unknown_viewer_is_ignored', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const server = new TapServer({ session: 'pong00002', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  const c = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join lands');
  t.clear();
  server.feedTransport(c, encodeEnvelope(ENV_TEXT, wrapS2C('ghost', enc('{"t":"ping"}'))));
  expect(collect(t)).toEqual([]);
  await server.close();
  twin.dispose();
});

// FUMINTAP: setGrid with a viewer that is behind (backpressured) and one
// whose join is mid-wait. Both end at the new grid; no frame is lost or
// duplicated; the marker keeps its place in the stream.
test('viewers_set_grid_keeps_a_backpressured_viewer_in_order_with_one_resize_marker', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'sgbehind1', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join');
  const X = (collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>).offset;
  t.clear();
  t.alwaysBlock = true;
  server.feed([{ kind: 'bytes', data: enc('AAAA') }]); // the viewer is now behind
  server.setGrid(100, 30);
  server.feed([{ kind: 'bytes', data: enc('BBBB') }]);
  t.alwaysBlock = false;
  for (let i = 0; i < 4; i++) t.drain();
  await waitUntil(() => collect(t).filter((f) => f.binary).length >= 2, 'both byte runs delivered');
  const frames = collect(t);
  const order = frames.map((f) => (f.text?.t ?? 'binary'));
  expect(order.filter((k) => k === 'resize').length).toBe(1);
  expect(order).toEqual(['binary', 'resize', 'binary']);
  const resize = frames[1].text as Extract<ServerFrame, { t: 'resize' }>;
  expect(resize.cols).toBe(100);
  expect(resize.rows).toBe(30);
  expect(resize.offset).toBe(X + 4);
  expect(frames[0].binary?.offset).toBe(X);
  expect(Buffer.from(frames[0].binary!.payload).toString('utf-8')).toBe('AAAA');
  expect(frames[2].binary?.offset).toBe(X + 4);
  expect(Buffer.from(frames[2].binary!.payload).toString('utf-8')).toBe('BBBB');
  await server.drainTwinQueue(); // the twin resize is queued behind the feeds
  expect(twin.cols).toBe(100);
  expect(twin.rows).toBe(30);
  await server.close();
  twin.dispose();
});

test('viewers_set_grid_while_a_join_waits_seeds_the_joiner_at_the_new_grid_once', async () => {
  const clock = fakeClock();
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'sgmid0001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000 });
  server.feed([{ kind: 'bytes', data: enc('AAAA') }]);
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026h`) }]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => server.withholder.syncOn, 'sync on');
  expect(kinds(t).includes('hello')).toBe(false); // the join is waiting
  server.setGrid(100, 30);
  server.feed([{ kind: 'bytes', data: enc(`${E}[?2026l`) }]);
  await waitUntil(() => kinds(t).includes('seed'), 'join lands');
  const frames = collect(t);
  const profile = frames.find((f) => f.text?.t === 'profile')?.text as Extract<ServerFrame, { t: 'profile' }>;
  expect(profile.cols).toBe(100);
  expect(profile.rows).toBe(30);
  expect(frames.filter((f) => f.text?.t === 'resize').length).toBe(0);
  expect(frames.filter((f) => f.text?.t === 'seed').length).toBe(1);
  const seed = frames.find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  t.clear();
  server.feed([{ kind: 'bytes', data: enc('ZZ') }]);
  const live = collect(t).filter((f) => f.binary);
  expect(live.length).toBe(1);
  expect(live[0].binary?.offset).toBe(seed.offset);
  expect(Buffer.from(live[0].binary!.payload).toString('utf-8')).toBe('ZZ');
  expect(twin.cols).toBe(100);
  expect(twin.rows).toBe(30);
  await server.close();
  twin.dispose();
});

// A busy join must explain itself: the decision's state goes to the debug
// sink (stderr in production). Six CI failures of the real-tap roundtrip
// reported a busy frame with an EMPTY tap stderr, so the stuck term was
// never named. Deleting the sink call fails this test.
test('viewers_busy_join_writes_its_state_to_the_debug_sink', async () => {
  const clock = fakeClock();
  const lines: string[] = [];
  const stubTwin = { feed: async () => {}, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'dbgsink01', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, quiesceMs: 0, joinWaitMs: 200, makeSeed: () => new Uint8Array(0), debugSink: (l) => lines.push(l) });
  const t = new MockTransport();
  server.setTwinPaused(true);
  server.feed([{ kind: 'bytes', data: enc('PAUSED') }]);
  openViewer(server, t, 'v1');
  // The producer sends once more, 600 ms in, bytes the earlier stages keep
  // (main.ts reports those through noteProducerOutput): the line must tell
  // the producer's silence from the stream's.
  clock.advance(600);
  server.noteProducerOutput();
  clock.advance(400);
  await waitUntil(() => collect(t).some((f) => f.text?.t === 'error' && f.text.code === 'busy'), 'busy while paused');
  const line = lines.find((l) => l.includes('join busy'));
  expect(line).toBeDefined();
  expect(line).toContain('twinOffset=0 head=6');
  expect(line).toContain('twinPaused=true');
  expect(line).toContain('syncOn=false');
  expect(line).toContain('producerSilentMs=400 lastFeedAgoMs=1000');
  expect(line).toMatch(/lastFeedAgoMs=\d+$/);
  server.setTwinPaused(false);
  await server.close();
});

// ---- the stall bound of a synchronized frame (SYNC_STALL_MS) ----
// A producer that sends `?2026h` and then nothing used to hold every join in
// busy for as long as it stayed silent. These tests step the fake clock to
// the bound from both sides and keep the stall check's scheduler in their
// own hands (`manualTimers`), so none of them depends on how fast the
// machine is: a check runs only when the join loop runs it, when the test
// fires the scheduled one, or when the test calls `endStalledSyncFrame()`.

const SYNC_ON = `${E}[?2026h`;
const SYNC_OFF = `${E}[?2026l`;

/** A fake clock that also counts its reads. A waiting join reads the clock
 * on every turn of its loop, so "read N more times" is the observable form
 * of "the join looked again and still waits" (no fixed sleep needed). */
function pollClock(start = 1_000_000) {
  let now = start;
  let reads = 0;
  return {
    now: () => {
      reads++;
      return now;
    },
    advance: (ms: number) => {
      now += ms;
    },
    polled: async (n = 12): Promise<void> => {
      const target = reads + n;
      await waitUntil(() => reads >= target, 'the waiting join polled again');
    },
  };
}

/** The stall check's scheduler, held by the test: nothing fires on its own. */
function manualTimers() {
  const pending: { cb: () => void; ms: number }[] = [];
  return {
    schedule: (cb: () => void, ms: number): (() => void) => {
      const entry = { cb, ms };
      pending.push(entry);
      return () => {
        const at = pending.indexOf(entry);
        if (at >= 0) pending.splice(at, 1);
      };
    },
    /** Delays of the checks scheduled right now. */
    delays: (): number[] => pending.map((p) => p.ms),
    /** Run the one scheduled check, the way its timer would. */
    fire: (): void => {
      expect(pending.length).toBe(1);
      pending.shift()!.cb();
    },
  };
}

/** Every binary frame a transport got, as (offset, bytes-as-latin1). */
const binaries = (t: MockTransport): { offset: number; text: string }[] =>
  collect(t)
    .filter((f) => f.binary)
    .map((f) => ({ offset: f.binary!.offset, text: Buffer.from(f.binary!.payload).toString('latin1') }));

const ringText = (server: TapServer): string => Buffer.from(server.ring.read(0, server.head)!).toString('latin1');

test('viewers_join_waits_one_tick_below_the_sync_stall_bound_and_lands_at_it', async () => {
  const twin = makeTwin(120, 40);
  const clock = pollClock();
  const timers = manualTimers();
  const lines: string[] = [];
  // Default seed maker on purpose: the real seed refuses a twin that is
  // still in synchronized output, so this join can only land if the frame
  // end reached the twin through the stream. The default join wait is the
  // one the bound has to fit inside. The scheduled check is never fired
  // here, so only the join loop's own look at the bound can end the frame.
  const server = new TapServer({ session: 'stall0001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: DEFAULT_JOIN_WAIT_MS, debugSink: (l) => lines.push(l) });
  const opened = enc(`AAAA${SYNC_ON}`);
  server.feed([{ kind: 'bytes', data: opened }]);
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');

  // One tick below the bound: the frame is not stalled yet, the join waits.
  clock.advance(SYNC_STALL_MS - 1);
  await clock.polled();
  expect(server.endStalledSyncFrame()).toBe(false);
  expect(server.withholder.syncOn).toBe(true);
  expect(server.head).toBe(opened.length);
  expect(kinds(t)).toEqual([]);
  expect(server.pendingJoinCount).toBe(1);

  // At the bound: the frame ends and the same join completes, well inside
  // its first wait, with no busy frame.
  clock.advance(1);
  await waitUntil(() => kinds(t).includes('seed'), 'join lands at the stall bound');
  const frames = collect(t);
  expect(kinds(t).slice(0, 3)).toEqual(['hello', 'profile', 'seed']);
  expect(frames.some((f) => f.text?.t === 'error')).toBe(false);
  expect(t.closed).toBe(false);
  const X = opened.length + enc(SYNC_OFF).length;
  const seed = frames.find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  expect(seed.offset).toBe(X);
  expect(server.head).toBe(X);
  expect(ringText(server)).toBe(`AAAA${SYNC_ON}${SYNC_OFF}`);
  expect(server.withholder.syncOn).toBe(false);
  expect(server.stats).toEqual({ joins: 1, degradedJoins: 0 });
  expect(lines.some((l) => l.includes('join busy'))).toBe(false);
  expect(lines.filter((l) => l.includes('synchronized frame stalled')).length).toBe(1);
  // The scheduled check is still waiting: it had no part in this.
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);

  // Live bytes continue from exactly the seed offset.
  t.clear();
  server.feed([{ kind: 'bytes', data: enc('ZZ') }]);
  expect(binaries(t)).toEqual([{ offset: X, text: 'ZZ' }]);
  await server.close();
  twin.dispose();
});

test('viewers_live_viewer_gets_a_stalled_sync_frame_ended_once_in_order', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const timers = manualTimers();
  const server = new TapServer({ session: 'stall0002', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'live before the frame opens');
  t.clear();

  // The bytes of a synchronized frame are not held back: the live viewer
  // has them the moment they are fed. What it lacks is the frame's end.
  const frame = `${SYNC_ON}FRAME`;
  server.feed([{ kind: 'bytes', data: enc(frame) }]);
  expect(binaries(t)).toEqual([{ offset: 0, text: frame }]);

  clock.advance(SYNC_STALL_MS - 1);
  expect(server.endStalledSyncFrame()).toBe(false);
  expect(binaries(t).length).toBe(1);
  expect(server.withholder.syncOn).toBe(true);

  clock.advance(1);
  expect(server.endStalledSyncFrame()).toBe(true);
  expect(binaries(t)).toEqual([
    { offset: 0, text: frame },
    { offset: frame.length, text: SYNC_OFF },
  ]);
  expect(server.withholder.syncOn).toBe(false);

  // Once: neither a second look nor more silence sends anything again.
  expect(server.endStalledSyncFrame()).toBe(false);
  clock.advance(SYNC_STALL_MS * 3);
  expect(server.endStalledSyncFrame()).toBe(false);
  expect(binaries(t).length).toBe(2);
  expect(server.head).toBe(frame.length + SYNC_OFF.length);
  expect(collect(t).every((f) => f.binary !== undefined)).toBe(true);
  expect(server.viewerCount).toBe(1);
  await server.close();
  twin.dispose();
});

test('viewers_late_sync_reset_after_a_stalled_end_changes_nothing_and_the_next_frame_is_normal', async () => {
  const twin = makeTwin(120, 40);
  const clock = pollClock();
  const timers = manualTimers();
  const server = new TapServer({ session: 'stall0003', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  const t1 = new MockTransport();
  openViewer(server, t1, 'v1');
  await waitUntil(() => kinds(t1).includes('seed'), 'v1 live from offset 0');
  server.feed([{ kind: 'bytes', data: enc(`${SYNC_ON}FRAME`) }]);
  clock.advance(SYNC_STALL_MS);
  expect(server.endStalledSyncFrame()).toBe(true);
  const afterEnd = server.head;

  // The producer wakes up and closes its frame late: one more redundant
  // reset at the next offset. Nothing is replayed and sync stays off.
  const before = binaries(t1).length;
  server.feed([{ kind: 'bytes', data: enc(SYNC_OFF) }]);
  expect(binaries(t1).slice(before)).toEqual([{ offset: afterEnd, text: SYNC_OFF }]);
  expect(server.head).toBe(afterEnd + SYNC_OFF.length);
  expect(server.withholder.syncOn).toBe(false);
  expect(server.endStalledSyncFrame()).toBe(false);
  expect(server.head).toBe(afterEnd + SYNC_OFF.length);

  // Nothing holds a join now.
  const t2 = new MockTransport();
  openViewer(server, t2, 'v2');
  await waitUntil(() => kinds(t2).includes('seed'), 'v2 joins after the late reset');
  const seed2 = collect(t2).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  expect(seed2.offset).toBe(afterEnd + SYNC_OFF.length);

  // The next frame is an ordinary one: a join waits inside it and lands on
  // the producer's own frame end.
  server.feed([{ kind: 'bytes', data: enc(`${SYNC_ON}NEXT`) }]);
  expect(server.withholder.syncOn).toBe(true);
  const t3 = new MockTransport();
  openViewer(server, t3, 'v3');
  await clock.polled();
  expect(kinds(t3)).toEqual([]);
  server.feed([{ kind: 'bytes', data: enc(`${SYNC_OFF}DONE`) }]);
  await waitUntil(() => kinds(t3).includes('seed'), 'v3 joins at the frame end');
  const seed3 = collect(t3).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  expect(seed3.offset).toBe(server.head);
  expect(server.withholder.syncOn).toBe(false);
  expect(server.stats).toEqual({ joins: 3, degradedJoins: 0 });
  for (const t of [t1, t2, t3]) expect(collect(t).some((f) => f.text?.t === 'error')).toBe(false);

  // v1 was live throughout: it has every byte exactly once, in order, with
  // offsets that add up to the head (the tap's frame end counted once).
  let at = 0;
  let got = '';
  for (const b of binaries(t1)) {
    expect(b.offset).toBe(at);
    at += b.text.length;
    got += b.text;
  }
  expect(at).toBe(server.head);
  expect(got).toBe(`${SYNC_ON}FRAME${SYNC_OFF}${SYNC_OFF}${SYNC_ON}NEXT${SYNC_OFF}DONE`);
  expect(got).toBe(ringText(server));
  await server.close();
  twin.dispose();
});

test('viewers_sync_frame_that_keeps_receiving_bytes_is_not_stalled_and_still_answers_busy', async () => {
  const twin = makeTwin(120, 40);
  const clock = pollClock();
  const timers = manualTimers();
  const lines: string[] = [];
  const server = new TapServer({ session: 'stall0004', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: DEFAULT_JOIN_WAIT_MS, makeSeed: () => new Uint8Array(0), debugSink: (l) => lines.push(l) });
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);
  await server.drainTwinQueue();
  const t = new MockTransport();
  openViewer(server, t, 'v1');

  // One byte every 400 ms: the frame is never silent for the bound, yet it
  // stays open across three stall bounds and across the join deadline.
  const step = 400;
  expect(step).toBeLessThan(SYNC_STALL_MS);
  let fed = 0;
  while ((fed + 1) * step < DEFAULT_JOIN_WAIT_MS) {
    clock.advance(step);
    await clock.polled();
    expect(server.endStalledSyncFrame()).toBe(false);
    expect(kinds(t)).toEqual([]);
    server.feed([{ kind: 'bytes', data: enc('x') }]);
    await server.drainTwinQueue();
    fed++;
  }
  expect(fed * step).toBeGreaterThan(SYNC_STALL_MS * 2);
  clock.advance(step);
  await waitUntil(() => collect(t).some((f) => f.text?.t === 'error' && f.text.code === 'busy'), 'busy at the join deadline');
  expect(kinds(t)).toEqual(['error']);
  expect(t.closed).toBe(true);
  expect(server.viewerCount).toBe(0);
  expect(server.stats).toEqual({ joins: 0, degradedJoins: 0 });
  expect(server.withholder.syncOn).toBe(true);
  expect(ringText(server)).toBe(SYNC_ON + 'x'.repeat(fed));
  expect(lines.find((l) => l.includes('join busy'))).toContain('syncOn=true');
  expect(lines.some((l) => l.includes('synchronized frame stalled'))).toBe(false);
  await server.close();
  twin.dispose();
});

// The stall bound measures the producer, not the stream. While an image is
// streaming (or a query is still being judged) the earlier stages swallow
// every chunk: nothing reaches `feed`, and main.ts reports the chunk through
// `noteProducerOutput()` instead. Such a frame is being written, not stalled.
test('viewers_producer_bytes_that_never_reach_the_stream_keep_a_sync_frame_open', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const timers = manualTimers();
  const lines: string[] = [];
  const server = new TapServer({ session: 'stall0007', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: (l) => lines.push(l) });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'live before the frame opens');
  t.clear();
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);

  // 3 s of swallowed chunks, 300 ms apart: three stall bounds of stream
  // silence, never one of producer silence.
  for (let i = 0; i < 10; i++) {
    clock.advance(300);
    server.noteProducerOutput();
    expect(server.endStalledSyncFrame()).toBe(false);
  }
  // The finished image arrives as a marker with no bytes: producer output too.
  clock.advance(300);
  server.feed([{ kind: 'imagedef', def: { id: 7, gen: 1, sha256: sha(enc('png')), mime: 'image/png', w: 16, h: 16, cols: 2, rows: 2 } }]);
  expect(server.withholder.syncOn).toBe(true);
  expect(server.head).toBe(SYNC_ON.length);

  // Then the producer really goes silent: the bound runs from its last byte.
  clock.advance(SYNC_STALL_MS - 1);
  expect(server.endStalledSyncFrame()).toBe(false);
  expect(binaries(t)).toEqual([{ offset: 0, text: SYNC_ON }]);
  clock.advance(1);
  expect(server.endStalledSyncFrame()).toBe(true);
  expect(binaries(t)).toEqual([
    { offset: 0, text: SYNC_ON },
    { offset: SYNC_ON.length, text: SYNC_OFF },
  ]);
  // The line names both silences: the stream's is the long one.
  const line = lines.find((l) => l.includes('synchronized frame stalled'));
  expect(line).toContain(`producerSilentMs=${SYNC_STALL_MS} lastFeedAgoMs=${11 * 300 + SYNC_STALL_MS}`);
  await server.close();
  twin.dispose();
});

// Live viewers have no join loop looking for them: the scheduled check is
// what ends their frame, and it has to come back until the bound is reached.
test('viewers_stall_check_re_arms_until_the_producer_has_been_silent_for_the_bound', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const timers = manualTimers();
  const server = new TapServer({ session: 'stall0008', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'live before the frame opens');
  t.clear();
  expect(timers.delays()).toEqual([]);

  // t=0: the frame opens and one check is scheduled a bound away.
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);
  // t=500: more bytes; still the one check.
  clock.advance(500);
  server.feed([{ kind: 'bytes', data: enc('AB') }]);
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);
  // t=1000: the check is due, 500 ms after the last byte. Not stalled: it
  // comes back for the 500 ms that are left.
  clock.advance(500);
  timers.fire();
  expect(server.withholder.syncOn).toBe(true);
  expect(binaries(t).length).toBe(2);
  expect(timers.delays()).toEqual([500]);
  // t=1500: a full bound of silence. The frame ends here, not never.
  clock.advance(500);
  timers.fire();
  expect(server.withholder.syncOn).toBe(false);
  expect(binaries(t)).toEqual([
    { offset: 0, text: SYNC_ON },
    { offset: 8, text: 'AB' },
    { offset: 10, text: SYNC_OFF },
  ]);
  // No frame open, nothing scheduled.
  expect(timers.delays()).toEqual([]);

  // A frame the producer closes itself leaves its check nothing to do.
  server.feed([{ kind: 'bytes', data: enc(`${SYNC_ON}C`) }]);
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);
  server.feed([{ kind: 'bytes', data: enc(SYNC_OFF) }]);
  const head = server.head;
  clock.advance(SYNC_STALL_MS);
  timers.fire();
  expect(server.head).toBe(head);
  expect(timers.delays()).toEqual([]);

  // Closing the server cancels a scheduled check.
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);
  expect(timers.delays()).toEqual([SYNC_STALL_MS]);
  await server.close();
  expect(timers.delays()).toEqual([]);
  twin.dispose();
});

// A frame that stalls inside a character or a sequence ends all the same, and
// what was sent of it is repeated behind the frame end. Where the stream ends
// is read from the stream itself: here the twin has not parsed the lead byte,
// so the join gate's ground tracker still reports ground.
test('viewers_stalled_sync_frame_ends_inside_a_half_sent_character_the_twin_has_not_parsed', async () => {
  const release: (() => void)[] = [];
  let hold = false;
  const stubTwin = {
    feed: (): Promise<void> => {
      if (!hold) return Promise.resolve();
      const { promise, resolve } = Promise.withResolvers<void>();
      release.push(resolve);
      return promise;
    },
    serialize: { serialize: () => '' },
  } as unknown as Twin;
  const clock = fakeClock();
  const timers = manualTimers();
  const server = new TapServer({ session: 'stall0005', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);
  await server.drainTwinQueue();
  hold = true;
  const ch = enc('é');
  server.feed([{ kind: 'bytes', data: ch.subarray(0, 1) }]);
  await waitUntil(() => release.length === 1, 'the twin holds the lead byte unparsed');
  clock.advance(SYNC_STALL_MS);
  expect(server.endStalledSyncFrame()).toBe(true);
  expect(ringText(server)).toBe(`${SYNC_ON}\xc3\x18${SYNC_OFF}\xc3`);
  expect(server.endStalledSyncFrame()).toBe(false);
  hold = false;
  for (const resolve of release) resolve();
  await server.close();
});

// A reseed resets the join gate's ground tracker (the twin starts over from
// a capture), while live viewers keep the stream they were sent.
test('viewers_stalled_sync_frame_ends_inside_a_half_sent_character_after_a_reseed', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const timers = manualTimers();
  const server = new TapServer({ session: 'stall0009', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  const ch = enc('é');
  server.feed([{ kind: 'bytes', data: new Uint8Array([...enc(SYNC_ON), ch[0]]) }]);
  await server.drainTwinQueue();

  // The reseed, in the order main.ts drives it: pause, drain, rebuild the
  // twin through the reseed facade, resume.
  server.setTwinPaused(true);
  await server.drainTwinQueue();
  const facade = server.reseedTwin();
  facade.reset();
  await facade.feed('captured ');
  server.setTwinPaused(false);

  clock.advance(SYNC_STALL_MS);
  expect(server.endStalledSyncFrame()).toBe(true);
  server.feed([{ kind: 'bytes', data: ch.subarray(1) }]);
  await server.drainTwinQueue();
  const viewer = makeTwin(120, 40);
  await viewer.feed(server.ring.read(0, server.head)!);
  expect(viewer.serialize.serialize()).toBe('é');
  expect(twin.serialize.serialize()).toBe('captured é');
  await server.close();
  viewer.dispose();
  twin.dispose();
});

// The tap's own frame end is in no tmux capture. If it is still queued for
// the twin when a reseed pause starts, the rule that skips overtaken items
// (their bytes are in the capture) must not drop it: a reseed that then
// gives up before it resets the twin would leave the twin in synchronized
// output while the withholder says off, and the seed refuses such a twin on
// every later join.
test('viewers_stalled_sync_frame_end_reaches_the_twin_when_a_reseed_pause_overtakes_it_and_gives_up', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  const timers = manualTimers();
  // Default seed maker: it is the one that refuses a twin still in the mode.
  const server = new TapServer({ session: 'stall0010', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: timers.schedule, quiesceMs: 0, joinWaitMs: 5000, debugSink: () => {} });
  // The same xterm field the seed reads; a missing one is an error here too.
  const twinInSync = (): boolean => {
    const term: unknown = twin.term;
    if (term === null || typeof term !== 'object' || !('modes' in term)) throw new Error('twin.term.modes is gone');
    const modes = term.modes;
    if (modes === null || typeof modes !== 'object' || !('synchronizedOutputMode' in modes)) throw new Error('twin.term.modes.synchronizedOutputMode is gone');
    return modes.synchronizedOutputMode === true;
  };
  server.feed([{ kind: 'bytes', data: enc(SYNC_ON) }]);
  await server.drainTwinQueue();
  expect(twinInSync()).toBe(true);

  // One more chunk the twin has not parsed yet, the frame end queued behind
  // it, and the pause starts before either runs.
  server.feed([{ kind: 'bytes', data: enc('X') }]);
  clock.advance(SYNC_STALL_MS);
  expect(server.endStalledSyncFrame()).toBe(true);
  server.setTwinPaused(true);
  await server.drainTwinQueue();
  // The reseed gives up here: no reset, no capture.
  server.setTwinPaused(false);
  expect(server.withholder.syncOn).toBe(false);
  expect(twinInSync()).toBe(false);

  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'a join lands after the abandoned reseed');
  expect(kinds(t).slice(0, 3)).toEqual(['hello', 'profile', 'seed']);
  const seed = collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
  expect(server.head).toBe(SYNC_ON.length + 1 + SYNC_OFF.length);
  expect(seed.offset).toBe(server.head);
  await server.close();
  twin.dispose();
});

/** Streams that stop inside something: what came, and the rest. `|` is the
 * cut in a stream; a character is cut after each of its bytes. */
function cutStreams(): Array<{ name: string; before: Uint8Array; rest: Uint8Array }> {
  const cuts = [
    `red ${E}|[31mtext`,
    `red ${E}[3|1mtext`,
    // The line feed inside the sequence ran when it came. The second one is
    // too long for the withholder to keep out of the stream until it ends.
    `one${E}[3\n|1mtwo`,
    `one${E}[${'3;'.repeat(40)}\n|1mtwo`,
    `one${E}(\n|0lqk${E}(Btwo`,
    `${E}]8;;http://a.b/|c${E}\\link${E}]8;;${E}\\ end`,
    `${E}]2;tit|le\x07text`,
    `${E}Pq#0;|2~${E}\\text`,
    `${E}[1m${E}(|0lqk${E}(Bend`,
  ].map((c) => ({ name: JSON.stringify(c), before: enc(`first ${c.split('|')[0]}`), rest: enc(c.split('|')[1]) }));
  // U+10EEEE is the image placeholder.
  for (const ch of ['é', '€', '\u{10EEEE}'].map(enc)) {
    for (let sent = 1; sent < ch.length; sent++) {
      cuts.push({ name: `${ch.length}-byte character after ${sent}`, before: new Uint8Array([...enc('first '), ...ch.subarray(0, sent)]), rest: new Uint8Array([...ch.subarray(sent), ...enc(' end')]) });
    }
  }
  return cuts;
}

for (const open of [false, true]) {
  test(`viewers_a_stream_stalled_inside_a_sequence_or_character_${open ? 'in_a_sync_frame_' : ''}seeds_a_join_and_shows_the_rest_once`, async () => {
    for (const { name, before, rest } of cutStreams()) {
      const twin = makeTwin(80, 24);
      const clock = fakeClock();
      const lines: string[] = [];
      const server = new TapServer({ session: 'cutseed01', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: manualTimers().schedule, quiesceMs: 0, joinWaitMs: 5000, debugSink: (l) => lines.push(l) });
      const live = new MockTransport();
      openViewer(server, live, 'live');
      await waitUntil(() => kinds(live).includes('seed'), 'live viewer');
      server.feed([{ kind: 'bytes', data: new Uint8Array([...enc(open ? SYNC_ON : ''), ...before]) }]);
      const late = new MockTransport();
      openViewer(server, late, 'late');
      clock.advance(SYNC_STALL_MS);
      await waitUntil(() => kinds(late).includes('seed'), `seed: ${name}`);
      expect(server.stats).toEqual({ joins: 2, degradedJoins: 0 });
      expect(lines.filter((l) => l.includes('join'))).toEqual([]);

      server.feed([{ kind: 'bytes', data: rest }]);
      await server.drainTwinQueue();
      const whole = makeTwin(80, 24);
      await whole.feed(before);
      await whole.feed(rest);
      const want = whole.serialize.serialize();
      expect({ name, twin: twin.serialize.serialize() }).toEqual({ name, twin: want });
      for (const t of [live, late]) {
        const viewer = makeTwin(80, 24);
        for (const f of collect(t)) if (f.binary) await viewer.feed(f.binary.payload);
        expect({ name, id: collect(t)[0].id, screen: viewer.serialize.serialize() }).toEqual({ name, id: collect(t)[0].id, screen: want });
        viewer.dispose();
      }
      await server.close();
      whole.dispose();
      twin.dispose();
    }
  });
}

test('viewers_a_join_waits_for_a_half_sent_character_until_its_producer_is_stalled', async () => {
  const twin = makeTwin(80, 24);
  const clock = pollClock();
  const server = new TapServer({ session: 'cutwait01', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000 });
  const ch = enc('é');
  server.feed([{ kind: 'bytes', data: ch.subarray(0, 1) }]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  clock.advance(SYNC_STALL_MS - 1);
  await clock.polled();
  expect(kinds(t)).toEqual([]);
  // The rest comes after all: an ordinary seed, with the whole character.
  server.feed([{ kind: 'bytes', data: ch.subarray(1) }]);
  await waitUntil(() => kinds(t).includes('binary'), 'seed');
  const viewer = makeTwin(80, 24);
  for (const f of collect(t)) if (f.binary) await viewer.feed(f.binary.payload);
  expect(viewer.serialize.serialize()).toBe('é');
  await server.close();
  viewer.dispose();
  twin.dispose();
});

test('viewers_bytes_an_earlier_stage_holds_do_not_keep_a_join_waiting_for_a_silent_producer', async () => {
  const twin = makeTwin(80, 24);
  const clock = pollClock();
  let held = 2;
  const server = new TapServer({ session: 'heldjoin1', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, stripPending: () => held });
  server.feed([{ kind: 'bytes', data: enc('text ') }]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  clock.advance(SYNC_STALL_MS - 1);
  await clock.polled();
  expect(kinds(t)).toEqual([]);
  clock.advance(1);
  await waitUntil(() => kinds(t).includes('seed'), 'seed');
  // The held bytes come out with the rest: the viewer gets them live.
  held = 0;
  server.feed([{ kind: 'bytes', data: enc(`${E}[31mred`) }]);
  await server.drainTwinQueue();
  const viewer = makeTwin(80, 24);
  for (const f of collect(t)) if (f.binary) await viewer.feed(f.binary.payload);
  expect(viewer.serialize.serialize()).toBe(twin.serialize.serialize());
  await server.close();
  viewer.dispose();
  twin.dispose();
});

test('viewers_a_frame_that_cannot_be_ended_stays_whole_and_costs_one_look_per_stream_position', async () => {
  for (const end of ['', '\xc3']) {
    const twin = makeTwin(80, 24);
    const clock = pollClock();
    const server = new TapServer({ session: 'longcut01', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, schedule: manualTimers().schedule, quiesceMs: 0, joinWaitMs: 5000, debugSink: () => {} });
    // A string in a frame that runs on for longer than the tap sends again.
    const stream = `${SYNC_ON}${E}]2;${'x'.repeat(70 * 1024)}${end}`;
    server.feed([{ kind: 'bytes', data: new Uint8Array(Buffer.from(stream, 'latin1')) }]);
    await server.drainTwinQueue();
    let reads = 0;
    const read = server.ring.read.bind(server.ring);
    server.ring.read = (from, maxLen) => {
      reads++;
      return read(from, maxLen);
    };
    clock.advance(SYNC_STALL_MS);
    const t = new MockTransport();
    openViewer(server, t, 'v1');
    await clock.polled(40);
    // Nothing cuts the string, and the waiting join does not read it again.
    expect(server.head).toBe(stream.length);
    expect(reads).toBe(1);
    server.feed([{ kind: 'bytes', data: enc(`\x07title set${SYNC_OFF}`) }]);
    await waitUntil(() => kinds(t).includes('binary'), 'seed');
    const viewer = makeTwin(80, 24);
    for (const f of collect(t)) if (f.binary) await viewer.feed(f.binary.payload);
    expect(viewer.serialize.serialize()).toBe('title set');
    await server.close();
    viewer.dispose();
    twin.dispose();
  }
});

test('viewers_a_join_that_cannot_be_seeded_answers_busy_closes_and_leaves_one_line', async () => {
  const cases: Array<{ stream: string; why: string }> = [
    // A character set the seed cannot restore, saved with the cursor.
    { stream: `${E}(A${E}7text`, why: 'charset not supported' },
    // A string that runs on without end.
    { stream: `${E}]2;${'x'.repeat(70 * 1024)}`, why: 'too long to send again' },
    // The same, cut inside a character: half a character is not all of it.
    { stream: `${E}]2;${'x'.repeat(70 * 1024)}\xc3`, why: 'too long to send again' },
  ];
  for (const { stream, why } of cases) {
    const twin = makeTwin(80, 24);
    const clock = fakeClock();
    const lines: string[] = [];
    const server = new TapServer({ session: 'refuse001', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, debugSink: (l) => lines.push(l) });
    server.feed([{ kind: 'bytes', data: new Uint8Array(Buffer.from(stream, 'latin1')) }]);
    clock.advance(SYNC_STALL_MS);
    const t = new MockTransport();
    openViewer(server, t, 'v1');
    await waitUntil(() => t.closed, `refused: ${why}`);
    expect(collect(t).map((f) => f.text)).toEqual([{ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }]);
    expect(lines.length).toBe(1);
    expect(lines[0]).toContain('join failed viewer=v1');
    expect(lines[0]).toContain(why);
    expect(server.viewerCount).toBe(0);
    await server.close();
    twin.dispose();
  }
});

// The default scheduler is a real timer. Real clock here (timer and stall
// rule must read the same one), and the wait is on the frame end arriving,
// not on a fixed sleep.
test('viewers_stall_timer_ends_an_abandoned_sync_frame_with_no_join_waiting', async () => {
  const twin = makeTwin(120, 40);
  const server = new TapServer({ session: 'stall0006', harness: 'omp', epoch: 'e'.repeat(32), twin, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0), debugSink: () => {} });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'live before the frame opens');
  const frame = `${SYNC_ON}FRAME`;
  server.feed([{ kind: 'bytes', data: enc(frame) }]);
  expect(binaries(t)).toEqual([{ offset: 0, text: frame }]);
  await waitUntil(() => binaries(t).length > 1, 'the stall timer ended the frame');
  expect(binaries(t)).toEqual([
    { offset: 0, text: frame },
    { offset: frame.length, text: SYNC_OFF },
  ]);
  expect(server.withholder.syncOn).toBe(false);
  await server.close();
  twin.dispose();
});

// A twin feed failure is swallowed into the broken latch; its cause must
// reach the sink, or a latched tap answers busy forever with no trace.
test('viewers_twin_feed_failure_cause_reaches_the_debug_sink', async () => {
  const lines: string[] = [];
  const stubTwin = { feed: async () => { throw new Error('boom-cause'); }, serialize: { serialize: () => '' } } as unknown as Twin;
  const server = new TapServer({ session: 'dbgsink02', harness: 'omp', epoch: 'e'.repeat(32), twin: stubTwin, quiesceMs: 0, joinWaitMs: 200, makeSeed: () => new Uint8Array(0), debugSink: (l) => lines.push(l) });
  server.feed([{ kind: 'bytes', data: enc('x') }]);
  await waitUntil(() => lines.some((l) => l.includes('boom-cause')), 'latch cause logged');
  expect(lines.join('\n')).toContain('latching broken');
  await server.close();
});

// ---- what a seed covers, and joins that cannot be served ----

const sendText = (server: TapServer, conn: Connection, id: string, raw: string): void =>
  server.feedTransport(conn, encodeEnvelope(ENV_TEXT, wrapS2C(id, enc(raw))));
const seedOf = (t: MockTransport) => collect(t).find((f) => f.text?.t === 'seed')?.text as Extract<ServerFrame, { t: 'seed' }>;
/** Parses at once; its history is as long as a twin keeps. */
const instantTwin = (): Twin => ({ feed: async () => {}, resize: () => {}, rows: 40, lineCount: () => 50_040, serialize: { serialize: () => '' } }) as unknown as Twin;
const MIB = 1024 * 1024;

test('viewers_seed_names_the_newest_marker_so_the_first_resume_replays_none_of_them', async () => {
  const clock = fakeClock();
  const epoch = 'e'.repeat(32);
  const server = new TapServer({ session: 'seedmseq1', harness: 'omp', epoch, twin: instantTwin(), now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => enc('SEED') });
  server.feed([{ kind: 'bytes', data: enc('AAAA') }]);
  server.setGrid(100, 30);
  server.feed([{ kind: 'bytes', data: enc('BBBB') }]);
  server.setGrid(90, 20);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'full join');
  const seed = seedOf(t);
  expect(seed.mseq).toBe(2);
  expect(seed.partial).toBeUndefined();

  // The client applied the seed and comes back: neither old grid is owed.
  const resume = { offset: seed.offset, mseq: seed.mseq!, epoch };
  const t2 = new MockTransport();
  openViewer(server, t2, 'v2', 'desktop', resume);
  expect(kinds(t2)).toEqual(['hello']);

  // A grid change after the seed still is.
  server.setGrid(80, 24);
  const t3 = new MockTransport();
  openViewer(server, t3, 'v3', 'desktop', resume);
  expect(kinds(t3)).toEqual(['hello', 'resize']);
  expect(collect(t3)[1].text).toMatchObject({ t: 'resize', seq: 3, cols: 80, rows: 24 });
  await server.close();
});

test('viewers_short_history_is_what_the_viewer_asked_for_and_says_it_is_partial', async () => {
  const seeds: number[] = [];
  const epoch = 'e'.repeat(32);
  const server = new TapServer({ session: 'shorthist', harness: 'omp', epoch, twin: instantTwin(), now: fakeClock().now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: (_twin, scrollback) => {
    seeds.push(scrollback);
    return enc('SEED');
  } });
  server.feed([{ kind: 'bytes', data: enc('text') }]);
  // A resume that cannot be served is a full join: short as well.
  const stale = { offset: 1, mseq: 0, epoch: 'f'.repeat(32) };
  for (const { profile, resume, history, lines, keeps } of [
    { profile: 'desktop', resume: null, history: 2000, lines: 2000, keeps: 50_000 },
    { profile: 'phone', resume: null, history: 2000, lines: 2000, keeps: 20_000 },
    { profile: 'desktop', resume: stale, history: 2000, lines: 2000, keeps: 50_000 },
    { profile: 'desktop', resume: null, history: 0, lines: 0, keeps: 50_000 },
    // Today's join, and one that asks for more than there is.
    { profile: 'desktop', resume: null, history: undefined, lines: 50_000, keeps: 50_000 },
    { profile: 'phone', resume: null, history: undefined, lines: 20_000, keeps: 20_000 },
    { profile: 'phone', resume: null, history: 60_000, lines: 20_000, keeps: 20_000 },
  ] as const) {
    const what = `${profile} ${history} ${resume === null ? 'new' : 'resume'}`;
    const t = new MockTransport();
    openViewer(server, t, 'v1', profile, resume, history);
    await waitUntil(() => kinds(t).includes('seed'), what);
    expect(seeds.at(-1), what).toBe(lines);
    expect(seedOf(t).partial, what).toBe(lines < keeps ? true : undefined);
    // The terminal the browser builds is the same one either way.
    expect(collect(t).find((f) => f.text?.t === 'profile')?.text, what).toMatchObject({ scrollback: keeps });
  }
  await server.close();
});

test('viewers_short_history_holds_the_newest_lines_and_is_whole_when_there_are_no_more', async () => {
  const twin = makeTwin(80, 24);
  const server = new TapServer({ session: 'shortreal', harness: 'omp', epoch: 'e'.repeat(32), twin, now: fakeClock().now, quiesceMs: 0, joinWaitMs: 5000 });
  let text = '';
  for (let i = 1; i <= 300; i++) text += `L${String(i).padStart(4, '0')}\r\n`;
  server.feed([{ kind: 'bytes', data: enc(text) }]);
  // 301 rows with the empty one the cursor is on: 24 on screen, 277 above.
  for (const [history, partial, first] of [
    [100, true, 178],
    [276, true, 2],
    [277, undefined, 1],
    [2000, undefined, 1],
  ] as const) {
    const t = new MockTransport();
    openViewer(server, t, 'v1', 'desktop', null, history);
    await waitUntil(() => kinds(t).includes('binary'), `history ${history}`);
    expect(seedOf(t).partial, String(history)).toBe(partial);
    const got = binaries(t).map((b) => b.text).join('').match(/L\d{4}/g) ?? [];
    expect([got[0], got.at(-1), got.length], String(history)).toEqual([`L${String(first).padStart(4, '0')}`, 'L0300', 301 - first]);
  }
  await server.close();
  twin.dispose();
});

test('viewers_join_mid_sequence_or_with_held_bytes_lands_once_the_producer_is_silent_and_is_busy_while_it_is_not', async () => {
  for (const [name, stream, held, tail] of [
    ['mid-sequence', `${E}]0;half a title`, 0, `${E}]0;half a title`],
    ['stripper holds bytes', 'text', 3, ''],
  ] as const) {
    const clock = pollClock();
    const server = new TapServer({ session: 'busygate1', harness: 'omp', epoch: 'e'.repeat(32), twin: instantTwin(), now: clock.now, quiesceMs: 0, joinWaitMs: DEFAULT_JOIN_WAIT_MS, stripPending: () => held, makeSeed: () => enc('SEED'), debugSink: () => {} });
    server.feed([{ kind: 'bytes', data: enc(stream) }]);
    await server.drainTwinQueue();
    // The producer sends something every 500 ms, so the end of the sequence
    // can still come: the join holds out for the whole wait.
    const busy = new MockTransport();
    openViewer(server, busy, 'v1');
    for (let waited = 500; waited < DEFAULT_JOIN_WAIT_MS; waited += 500) {
      clock.advance(500);
      server.noteProducerOutput();
      await clock.polled();
      expect(kinds(busy), name).toEqual([]);
    }
    clock.advance(500);
    await waitUntil(() => busy.closed, `${name}: closed`);
    expect(collect(busy).map((f) => f.text), name).toEqual([{ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }]);
    expect(server.viewerCount, name).toBe(0);
    expect(server.stats, name).toEqual({ joins: 0, degradedJoins: 0 });

    // Silent for the bound: the screen comes, with the unfinished bytes that
    // are in the stream already. Held bytes are not, they come live.
    server.noteProducerOutput();
    const t = new MockTransport();
    openViewer(server, t, 'v2');
    clock.advance(SYNC_STALL_MS - 1);
    await clock.polled();
    expect(kinds(t), name).toEqual([]);
    clock.advance(1);
    await waitUntil(() => kinds(t).includes('seed'), `${name}: seed`);
    expect(seedOf(t), name).toMatchObject({ offset: server.head, len: 4 + tail.length });
    expect(binaries(t), name).toEqual([{ offset: server.head, text: `SEED${tail}` }]);
    await server.close();
  }
});

test('viewers_join_whose_seed_cannot_be_built_answers_busy_and_closes', async () => {
  const clock = fakeClock();
  const lines: string[] = [];
  const server = new TapServer({ session: 'seedthrow', harness: 'omp', epoch: 'e'.repeat(32), twin: instantTwin(), now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => { throw new Error('no such charset'); }, debugSink: (l) => lines.push(l) });
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => t.closed, 'closed');
  expect(collect(t).map((f) => f.text)).toEqual([{ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }]);
  expect(server.viewerCount).toBe(0);
  expect(lines.some((l) => l.includes('no such charset'))).toBe(true);
  await server.close();
});

test('viewers_join_on_a_pane_that_never_pauses_lands_after_a_quarter_second_without_losing_a_byte', async () => {
  const clock = pollClock();
  const server = new TapServer({ session: 'noisy0001', harness: 'omp', epoch: 'e'.repeat(32), twin: instantTwin(), now: clock.now, quiesceMs: 50, joinWaitMs: DEFAULT_JOIN_WAIT_MS, makeSeed: () => new Uint8Array(0) });
  const t = new MockTransport();
  server.feed([{ kind: 'bytes', data: enc('0') }]);
  openViewer(server, t, 'v1');
  // One byte every 20 ms: never 50 ms of silence.
  let elapsed = 0;
  while (elapsed < 240) {
    clock.advance(20);
    elapsed += 20;
    server.feed([{ kind: 'bytes', data: enc('x') }]);
    await server.drainTwinQueue();
    await clock.polled(3);
    expect(kinds(t)).toEqual([]);
  }
  clock.advance(20);
  server.feed([{ kind: 'bytes', data: enc('x') }]);
  await waitUntil(() => server.stats.joins === 1, 'the noisy join lands');
  expect(server.stats).toEqual({ joins: 1, degradedJoins: 1 });
  // Live bytes start exactly where the seed ends.
  const seed = seedOf(t);
  expect(seed.offset).toBe(server.head);
  server.feed([{ kind: 'bytes', data: enc('yz') }]);
  expect(binaries(t)).toEqual([{ offset: seed.offset, text: 'yz' }]);
  await server.close();
});

// ---- the seed pump ----

test('viewers_seed_larger_than_the_lag_limit_waits_for_the_transport_and_goes_ahead_of_markers_and_live_bytes', async () => {
  const clock = fakeClock();
  const seedBytes = new Uint8Array(9 * MIB);
  for (let i = 0; i < seedBytes.length; i++) seedBytes[i] = (i * 31 + (i >> 16)) & 0xff;
  const server = new TapServer({ session: 'seedpump1', harness: 'omp', epoch: 'e'.repeat(32), twin: instantTwin(), now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => seedBytes });
  server.feed([{ kind: 'bytes', data: enc('0123') }]);
  const t = new MockTransport();
  t.alwaysBlock = true;
  openViewer(server, t, 'v1');
  await waitUntil(() => server.stats.joins === 1, 'join');
  // The transport is full: the text frames went out, no seed byte did.
  expect(kinds(t)).toEqual(['hello', 'profile', 'seed']);

  // Output during the seed neither drops the viewer nor overtakes the seed.
  server.setGrid(100, 30);
  server.feed([{ kind: 'bytes', data: enc('Z') }]);
  expect(server.viewerCount).toBe(1);
  t.clear();
  t.drain();
  expect(collect(t).map((f) => f.binary?.payload.length)).toEqual([64 * 1024]);
  t.drainAll();
  const frames = collect(t);
  expect(frames.slice(-2).map((f) => f.text?.t ?? 'binary')).toEqual(['resize', 'binary']);
  expect(frames.at(-1)?.binary?.offset).toBe(4);
  expect(Buffer.from(frames.at(-1)!.binary!.payload).toString('utf-8')).toBe('Z');
  const seedFrames = frames.slice(0, -2);
  expect(seedFrames.every((f) => f.binary?.offset === 4)).toBe(true);
  expect(sha(Buffer.concat(seedFrames.map((f) => Buffer.from(f.binary!.payload))))).toBe(sha(seedBytes));
  expect(t.closed).toBe(false);
  await server.close();
});

test('viewers_may_lag_further_while_a_seed_is_sent_and_catches_up_then_has_the_ordinary_limit_again', async () => {
  const clock = fakeClock();
  const server = new TapServer({ session: 'seedlag01', harness: 'omp', epoch: 'e'.repeat(32), twin: instantTwin(), now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(128 * 1024) });
  const chunk = new Uint8Array(MIB).fill(0x61);
  const t = new MockTransport();
  t.alwaysBlock = true;
  openViewer(server, t, 'v1');
  await waitUntil(() => server.stats.joins === 1, 'join');
  t.clear();
  for (let i = 0; i < 20; i++) server.feed([{ kind: 'bytes', data: chunk }]);
  expect(server.viewerCount).toBe(1);
  t.drainAll();
  // Two seed frames, then all 20 MiB in order: the end of the seed did not
  // bring the ordinary limit down on a viewer that is still behind.
  let at = 0;
  for (const f of collect(t).slice(2)) {
    expect(f.binary?.offset).toBe(at);
    at += f.binary!.payload.length;
  }
  expect(at).toBe(20 * MIB);

  // Caught up: from here 8 MiB is the limit, as for every live viewer.
  for (let i = 0; i < 9; i++) server.feed([{ kind: 'bytes', data: chunk }]);
  expect(server.viewerCount).toBe(0);
  expect(t.closed).toBe(true);

  // The larger allowance has an end too.
  const t2 = new MockTransport();
  t2.alwaysBlock = true;
  openViewer(server, t2, 'v2');
  await waitUntil(() => server.stats.joins === 2, 'second join');
  for (let i = 0; i < 25; i++) server.feed([{ kind: 'bytes', data: chunk }]);
  expect(collect(t2).at(-1)?.text).toMatchObject({ t: 'error', code: 'too-far-behind' });
  expect(t2.closed).toBe(true);
  await server.close();
});

// ---- twin feeds ----

/** A twin that logs its feeds and resizes in order. */
function loggingTwin() {
  const log: string[] = [];
  const twin = {
    feed: async (b: Uint8Array) => {
      log.push(Buffer.from(b).toString('latin1'));
    },
    resize: (c: number, r: number) => {
      log.push(`<resize ${c}x${r}>`);
    },
    serialize: { serialize: () => '' },
  } as unknown as Twin;
  return { log, twin };
}

test('viewers_records_waiting_for_the_twin_are_fed_together_with_nothing_lost', async () => {
  const clock = fakeClock();
  const { log, twin } = loggingTwin();
  const server = new TapServer({ session: 'coalesce1', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  let sent = '';
  for (let i = 0; i < 1000; i++) {
    const record = `${i};`.padEnd(1024, '.');
    sent += record;
    server.feed([{ kind: 'bytes', data: enc(record) }]);
  }
  await server.drainTwinQueue();
  // 1,000 KiB in feeds of at most 256 KiB, not in 1,000 feeds.
  expect(log.length).toBe(4);
  expect(Math.max(...log.map((s) => s.length))).toBe(256 * 1024);
  expect(log.join('') === sent).toBe(true);
  // The twin's position is the end of the last feed: a join lands at head.
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join');
  expect(seedOf(t).offset).toBe(sent.length);
  await server.close();
});

test('viewers_waiting_twin_feeds_are_not_merged_across_a_grid_change_or_a_reseed_pause', async () => {
  const clock = fakeClock();
  const { log, twin } = loggingTwin();
  const server = new TapServer({ session: 'coalesce2', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const feed = (s: string) => server.feed([{ kind: 'bytes', data: enc(s) }]);
  feed('A');
  feed('B');
  server.setGrid(100, 30);
  feed('C');
  feed('D');
  await server.drainTwinQueue();
  expect(log).toEqual(['AB', '<resize 100x30>', 'CD']);

  // Bytes from before the pause are in the reseed's capture and are skipped;
  // the ones that came during it are not and must reach the twin.
  log.length = 0;
  feed('old');
  server.setTwinPaused(true);
  const drained = server.drainTwinQueue();
  feed('new1');
  feed('new2');
  await drained;
  expect(log).toEqual([]);
  server.setTwinPaused(false);
  feed('after');
  await server.drainTwinQueue();
  expect(log).toEqual(['new1new2', 'after']);
  await server.close();
});

test('viewers_output_of_a_pause_is_fed_from_exactly_the_point_the_capture_reaches', async () => {
  const clock = fakeClock();
  const { log, twin } = loggingTwin();
  const server = new TapServer({ session: 'coalesce3', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, makeSeed: () => new Uint8Array(0) });
  const feed = (s: string) => server.feed([{ kind: 'bytes', data: enc(s) }]);
  // One queued feed holds output from both sides of the capture.
  feed('before the pause;');
  await server.drainTwinQueue();
  log.length = 0;
  server.setTwinPaused(true);
  feed('shown1;');
  feed('shown2;');
  const capturedTo = server.head;
  feed('new1;');
  feed('new2;');
  server.setTwinPaused(false, capturedTo);
  await server.drainTwinQueue();
  expect(log).toEqual(['new1;new2;']);

  // Everything is in the capture: nothing is fed, and joins still open.
  log.length = 0;
  server.setTwinPaused(true);
  feed('shown3;');
  server.setTwinPaused(false, server.head);
  await server.drainTwinQueue();
  expect(log).toEqual([]);
  const t = new MockTransport();
  openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'join');
  expect(seedOf(t).offset).toBe(server.head);

  // A reseed that failed captured nothing: all of it is fed.
  server.setTwinPaused(true);
  feed('kept1;');
  feed('kept2;');
  server.setTwinPaused(false);
  await server.drainTwinQueue();
  expect(log).toEqual(['kept1;kept2;']);
  await server.close();
});

// ---- park / unpark ----

/** One live viewer `v1` on an instant twin. `gate.held` > 0 keeps every join
 * waiting (bytes held by the stripper) until the producer has been silent for
 * SYNC_STALL_MS, so for as long as the test leaves the clock alone; `seeds`
 * lists the history sizes the seed maker was asked for. */
async function parkRig(session: string, seed: Uint8Array = enc('SEED')) {
  const clock = pollClock();
  const gate = { held: 0 };
  const seeds: number[] = [];
  const server = new TapServer({
    session,
    harness: 'omp',
    epoch: 'e'.repeat(32),
    twin: instantTwin(),
    now: clock.now,
    quiesceMs: 0,
    joinWaitMs: DEFAULT_JOIN_WAIT_MS,
    stripPending: () => gate.held,
    makeSeed: (_twin, scrollback) => {
      seeds.push(scrollback);
      return seed;
    },
    debugSink: () => {},
  });
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  await waitUntil(() => kinds(t).includes('seed'), 'v1 live');
  t.clear();
  seeds.length = 0;
  return {
    clock,
    gate,
    seeds,
    server,
    t,
    conn,
    send: (raw: string) => sendText(server, conn, 'v1', raw),
    feed: (s: string) => server.feed([{ kind: 'bytes', data: enc(s) }]),
  };
}
const PARK = '{"t":"park"}';
const UNPARK = '{"t":"unpark"}';
const PING = '{"t":"ping"}';

test('viewers_parked_viewer_gets_only_pongs_and_unpark_replays_what_it_missed_in_order', async () => {
  const { server, t, conn, send, feed, seeds } = await parkRig('parkplain');
  server.feedTransport(conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'typed', viewer: 'v1' }))));
  feed('live');
  t.clear();
  send(PARK);
  feed('AAAA');
  feed(`${E}]52;c;aGk=\x07`);
  server.setGrid(100, 30);
  feed('BBBB');
  expect(collect(t)).toEqual([]);
  send(PING);
  expect(collect(t).map((f) => f.text)).toEqual([{ t: 'pong' }]);

  t.clear();
  send(UNPARK);
  // The grid change sits between the bytes written for the two grids. The
  // clipboard write was for someone looking at the terminal then.
  expect(kinds(t)).toEqual(['binary', 'resize', 'binary']);
  expect(collect(t)[1].text).toMatchObject({ cols: 100, rows: 30, offset: 8 });
  expect(binaries(t)).toEqual([
    { offset: 4, text: 'AAAA' },
    { offset: 8, text: 'BBBB' },
  ]);
  expect(seeds).toEqual([]);

  // Live again, and nothing is owed twice.
  t.clear();
  feed('C');
  expect(binaries(t)).toEqual([{ offset: 12, text: 'C' }]);
  send(PARK);
  t.clear();
  send(UNPARK);
  expect(collect(t)).toEqual([]);
  await server.close();
});

test('viewers_parked_viewer_never_falls_behind_and_a_long_absence_brings_the_current_screen', async () => {
  const { server, t, send, feed, seeds } = await parkRig('parklong1');
  server.feed([{ kind: 'imagedef', def: { id: 3, gen: 1, sha256: sha(enc('png')), mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1 } }]);
  feed('x');
  t.clear();
  send(PARK);
  server.setGrid(100, 30);
  for (let i = 0; i < 40; i++) server.feed([{ kind: 'bytes', data: new Uint8Array(MIB).fill(0x61) }]);
  expect(server.viewerCount).toBe(1);
  expect(collect(t)).toEqual([]);
  send(UNPARK);
  await waitUntil(() => kinds(t).includes('seed'), 'screen');
  const X = server.head;
  // No hello and no profile: the viewer kept its terminal.
  expect(collect(t).map((f) => f.text ?? 'bytes')).toEqual([
    { t: 'resize', seq: 0, offset: X, cols: 100, rows: 30 },
    { t: 'imagedef', seq: 0, id: 3, gen: 1, sha256: sha(enc('png')), mime: 'image/png', w: 8, h: 8, cols: 1, rows: 1, offset: X },
    { t: 'seed', offset: X, len: 4, mseq: 2, partial: true },
    'bytes',
  ]);
  expect(seeds).toEqual([2000]);
  t.clear();
  feed('Z');
  expect(binaries(t)).toEqual([{ offset: X, text: 'Z' }]);
  await server.close();
});

test('viewers_unpark_prefers_a_new_screen_much_earlier_on_the_alternate_screen', async () => {
  for (const [session, enter, missed, replay] of [
    ['parkmain1', '', MIB, true],
    ['parkmain2', '', MIB + 1, false],
    ['parkaltt1', `${E}[?1049h`, 256 * 1024, true],
    ['parkaltt2', `${E}[?1049h`, 256 * 1024 + 1, false],
  ] as const) {
    const { server, t, send, feed } = await parkRig(session);
    if (enter !== '') feed(enter);
    t.clear();
    send(PARK);
    server.feed([{ kind: 'bytes', data: new Uint8Array(missed).fill(0x61) }]);
    send(UNPARK);
    await waitUntil(() => t.written.length > 0, 'an answer');
    expect(kinds(t).includes('seed'), session).toBe(!replay);
    if (replay) expect(binaries(t).reduce((n, b) => n + b.text.length, 0), session).toBe(missed);
    await server.close();
  }
});

test('viewers_park_drops_the_rest_of_a_seed_and_unpark_sends_a_whole_new_one', async () => {
  const seed = new Uint8Array(256 * 1024).fill(0x73);
  const { server, t } = await parkRig('parkseed1', seed);
  // A second, blocked connection whose seed is still on its way.
  const t2 = new MockTransport();
  t2.alwaysBlock = true;
  const c2 = openViewer(server, t2, 'v2');
  await waitUntil(() => server.stats.joins === 2, 'v2 joined');
  t2.drain();
  expect(binaries(t2).length).toBe(1);
  sendText(server, c2, 'v2', PARK);
  t2.clear();
  t2.drainAll();
  expect(collect(t2)).toEqual([]);
  // It missed no byte, but it has only a quarter of a screen.
  sendText(server, c2, 'v2', UNPARK);
  await waitUntil(() => kinds(t2).includes('seed'), 'new screen');
  t2.drainAll();
  expect(kinds(t2)).toEqual(['resize', 'seed', 'binary', 'binary', 'binary', 'binary']);
  expect(seedOf(t2)).toMatchObject({ len: seed.length, partial: true });
  expect(binaries(t2).reduce((n, b) => n + b.text.length, 0)).toBe(seed.length);
  // The viewer beside it was never touched.
  expect(collect(t)).toEqual([]);
  await server.close();
});

test('viewers_park_before_the_first_screen_answers_hello_at_once_and_sends_no_screen_until_unpark', async () => {
  const { server, gate, clock, seeds } = await parkRig('parkjoin1');
  gate.held = 1;
  const t2 = new MockTransport();
  const c2 = openViewer(server, t2, 'v2');
  await clock.polled();
  expect(kinds(t2)).toEqual([]);
  sendText(server, c2, 'v2', PARK);
  expect(kinds(t2)).toEqual(['hello', 'profile']);
  await waitUntil(() => server.pendingJoinCount === 0, 'the waiting join ended');
  gate.held = 0;
  server.feed([{ kind: 'bytes', data: enc('text') }]);
  expect(kinds(t2)).toEqual(['hello', 'profile']);
  expect(seeds).toEqual([]);
  t2.clear();
  sendText(server, c2, 'v2', UNPARK);
  await waitUntil(() => kinds(t2).includes('seed'), 'screen');
  expect(kinds(t2)).toEqual(['resize', 'seed', 'binary']);
  expect(seedOf(t2)).toMatchObject({ offset: 4, partial: true });
  await server.close();
});

test('viewers_park_while_an_unpark_waits_for_the_gate_goes_back_to_silence', async () => {
  const { server, t, send, gate, clock, seeds } = await parkRig('parkwait1');
  send(PARK);
  server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  gate.held = 1;
  send(UNPARK);
  await clock.polled();
  // The hello is long out, so a probe is answered during the wait too.
  send(PING);
  expect(kinds(t)).toEqual(['pong']);
  send(PARK);
  gate.held = 0;
  await waitUntil(() => server.pendingJoinCount === 0, 'the waiting join ended');
  server.feed([{ kind: 'bytes', data: enc('more') }]);
  expect(kinds(t)).toEqual(['pong']);
  expect(seeds).toEqual([]);
  t.clear();
  send(UNPARK);
  await waitUntil(() => kinds(t).includes('seed'), 'screen');
  expect(kinds(t)).toEqual(['resize', 'seed', 'binary']);
  await server.close();
});

test('viewers_unpark_that_never_reaches_the_gate_answers_busy_and_closes', async () => {
  const { server, t, send, clock } = await parkRig('parkbusy1');
  send(PARK);
  server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  server.holdJoins(true);
  send(UNPARK);
  await clock.polled();
  clock.advance(DEFAULT_JOIN_WAIT_MS);
  await waitUntil(() => t.closed, 'closed');
  expect(collect(t).map((f) => f.text)).toEqual([{ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }]);
  expect(server.viewerCount).toBe(0);
  await server.close();
});

test('viewers_double_park_keeps_the_first_place_and_unpark_without_a_park_does_nothing', async () => {
  const { server, t, send, feed } = await parkRig('parktwice');
  send(UNPARK);
  expect(collect(t)).toEqual([]);
  feed('A');
  expect(binaries(t)).toEqual([{ offset: 0, text: 'A' }]);
  t.clear();
  send(PARK);
  feed('B');
  send(PARK);
  feed('C');
  expect(collect(t)).toEqual([]);
  send(UNPARK);
  expect(binaries(t)).toEqual([{ offset: 1, text: 'BC' }]);
  send(UNPARK);
  expect(binaries(t).length).toBe(1);
  await server.close();
});

test('viewers_marker_queued_behind_a_full_transport_when_parked_is_sent_once_after_unpark', async () => {
  const { server, t, send, feed } = await parkRig('parkqueue');
  t.alwaysBlock = true;
  feed('A');
  server.setGrid(100, 30);
  expect(kinds(t)).toEqual(['binary']);
  send(PARK);
  t.alwaysBlock = false;
  t.drainAll();
  expect(kinds(t)).toEqual(['binary']);
  t.clear();
  send(UNPARK);
  expect(collect(t).map((f) => f.text)).toEqual([{ t: 'resize', seq: 1, offset: 1, cols: 100, rows: 30 }]);
  await server.close();
});

test('viewers_disconnect_or_close_while_parked_or_waiting_to_unpark_leaves_nothing_behind', async () => {
  const parked = await parkRig('parkgone1');
  parked.send(PARK);
  parked.t.disconnect();
  expect(parked.server.viewerCount).toBe(0);
  parked.feed('A');
  parked.send(UNPARK);
  expect(collect(parked.t)).toEqual([]);
  await parked.server.close();

  const waiting = await parkRig('parkgone2');
  waiting.send(PARK);
  waiting.server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  waiting.gate.held = 1;
  waiting.send(UNPARK);
  waiting.server.feedTransport(waiting.conn, encodeEnvelope(ENV_CONTROL, enc(encodeControlMessage({ t: 'viewer-close', viewer: 'v1' }))));
  waiting.clock.advance(DEFAULT_JOIN_WAIT_MS);
  await waitUntil(() => waiting.server.pendingJoinCount === 0, 'the waiting join ended');
  expect(waiting.server.viewerCount).toBe(0);
  expect(collect(waiting.t)).toEqual([]);
  await waiting.server.close();
});

test('viewers_resume_request_while_parked_ends_the_park', async () => {
  const { server, t, send, feed, seeds } = await parkRig('parkresum');
  feed('0123');
  send(PARK);
  feed('4567');
  t.clear();
  send(`{"t":"resumefrom","offset":2,"mseq":0,"epoch":"${'e'.repeat(32)}"}`);
  expect(kinds(t)).toEqual(['hello', 'binary']);
  expect(binaries(t)).toEqual([{ offset: 2, text: '234567' }]);
  feed('8');
  expect(binaries(t).at(-1)).toEqual({ offset: 8, text: '8' });

  // One the ring cannot serve is a full join, exactly as on a live viewer.
  send(PARK);
  t.clear();
  send(`{"t":"resumefrom","offset":2,"mseq":0,"epoch":"${'f'.repeat(32)}"}`);
  await waitUntil(() => kinds(t).includes('seed'), 'full join');
  expect(kinds(t)).toEqual(['hello', 'profile', 'seed', 'binary']);
  expect(seedOf(t).partial).toBeUndefined();
  expect(seeds).toEqual([50000]);
  await server.close();
});

test('viewers_exit_reaches_every_connected_viewer_once_after_what_it_missed', async () => {
  // A live viewer that has everything: no later byte will carry the marker.
  const idle = await parkRig('parkexit1');
  idle.server.recordExit(null);
  expect(collect(idle.t).map((f) => f.text)).toEqual([{ t: 'exit', seq: 1, code: null, offset: 0 }]);
  await idle.server.close();

  // Behind a full transport the exit is still on its way: a park that comes
  // now must not take it away.
  const slow = await parkRig('parkexit5');
  slow.t.alwaysBlock = true;
  slow.feed('A');
  slow.server.recordExit(3);
  slow.send(PARK);
  expect(kinds(slow.t)).toEqual(['binary']);
  slow.t.drainAll();
  expect(kinds(slow.t)).toEqual(['binary', 'exit']);
  await slow.server.close();

  const near = await parkRig('parkexit2');
  near.send(PARK);
  near.feed('bye');
  near.server.recordExit(null);
  expect(kinds(near.t)).toEqual(['binary', 'exit']);
  await near.server.close();

  // The exit is recorded while two screens still wait for the gate: the new
  // one of a parked viewer and the first one of a viewer that just connected.
  const far = await parkRig('parkexit3');
  far.send(PARK);
  far.server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  far.gate.held = 1;
  const first = new MockTransport();
  openViewer(far.server, first, 'v2');
  far.server.recordExit(null);
  await far.clock.polled();
  expect(kinds(far.t)).toEqual([]);
  expect(kinds(first)).toEqual([]);
  far.gate.held = 0;
  await waitUntil(() => kinds(far.t).includes('exit') && kinds(first).includes('exit'), 'both exits');
  expect(kinds(far.t)).toEqual(['resize', 'seed', 'binary', 'exit']);
  expect(kinds(first)).toEqual(['hello', 'profile', 'seed', 'binary', 'exit']);
  // The seed does not claim the exit, or a client would skip it.
  expect(seedOf(far.t).mseq).toBe(0);
  expect(seedOf(first).mseq).toBe(0);
  await far.server.close();

  // No screen can be taken at all: still the exit.
  const stuck = await parkRig('parkexit4');
  stuck.send(PARK);
  stuck.server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  stuck.server.holdJoins(true);
  stuck.server.recordExit(null);
  await stuck.clock.polled();
  stuck.clock.advance(DEFAULT_JOIN_WAIT_MS);
  await waitUntil(() => stuck.t.closed, 'closed');
  expect(kinds(stuck.t)).toEqual(['exit', 'error']);
  await stuck.server.close();
});

test('viewers_joining_a_dead_terminal_get_its_screen_and_no_exit_while_a_resume_replays_it', async () => {
  const { server } = await parkRig('deadjoin1');
  const epoch = 'e'.repeat(32);
  server.setGrid(100, 30);
  server.recordExit(3);
  const late = new MockTransport();
  const lateConn = openViewer(server, late, 'v2');
  await waitUntil(() => kinds(late).includes('seed'), 'late join');
  expect(kinds(late)).toEqual(['hello', 'profile', 'seed', 'binary']);
  // Its seed covers the end as well, so its own resume brings no exit either.
  const seed = seedOf(late);
  expect(seed.mseq).toBe(2);
  const again = new MockTransport();
  openViewer(server, again, 'v3', 'desktop', { offset: seed.offset, mseq: seed.mseq!, epoch });
  expect(kinds(again)).toEqual(['hello']);
  // A client that was away when the program ended learns it from the replay.
  const away = new MockTransport();
  openViewer(server, away, 'v4', 'desktop', { offset: seed.offset, mseq: 1, epoch });
  expect(kinds(away)).toEqual(['hello', 'exit']);

  // The dead terminal can be parked and shown again without a report of the
  // old end.
  late.clear();
  sendText(server, lateConn, 'v2', PARK);
  sendText(server, lateConn, 'v2', UNPARK);
  expect(collect(late)).toEqual([]);
  await server.close();
});

test('viewers_program_that_runs_again_can_be_parked_joined_and_ended_a_second_time', async () => {
  const { server, t, send, feed } = await parkRig('respawn01');
  server.recordExit(3);
  expect(kinds(t)).toEqual(['exit']);
  server.recordRespawn();
  t.clear();
  send(PARK);
  feed('new');
  expect(collect(t)).toEqual([]);

  const late = new MockTransport();
  openViewer(server, late, 'v2');
  await waitUntil(() => kinds(late).includes('seed'), 'join after the respawn');
  expect(kinds(late)).toEqual(['hello', 'profile', 'seed', 'binary']);
  expect(seedOf(late).mseq).toBe(1);

  late.clear();
  server.recordExit(4);
  const second: ServerFrame = { t: 'exit', seq: 2, code: 4, offset: 3 };
  expect(collect(late).map((f) => f.text)).toEqual([second]);
  // The parked viewer gets what it missed first, and only the new end.
  expect(kinds(t)).toEqual(['binary', 'exit']);
  expect(collect(t)[1].text).toEqual(second);
  await server.close();
});

test('viewers_waiting_for_a_screen_when_the_program_runs_again_get_the_live_screen_and_no_exit', async () => {
  const { server, gate } = await parkRig('respawn02');
  gate.held = 1;
  const t = new MockTransport();
  openViewer(server, t, 'v2');
  server.recordExit(3);
  server.recordRespawn();
  gate.held = 0;
  await waitUntil(() => kinds(t).includes('seed'), 'screen');
  expect(kinds(t)).toEqual(['hello', 'profile', 'seed', 'binary']);
  expect(seedOf(t).mseq).toBe(1);
  await server.close();
});

test('viewers_resume_into_a_program_that_runs_again_does_not_replay_the_old_exit', async () => {
  const { server, feed } = await parkRig('respawn03');
  feed('0123');
  server.recordExit(3);
  server.recordRespawn();
  server.setGrid(100, 30);
  // A client that does not read `seed.mseq` names no marker at all.
  const away = new MockTransport();
  openViewer(server, away, 'v2', 'desktop', { offset: 4, mseq: 0, epoch: 'e'.repeat(32) });
  expect(kinds(away)).toEqual(['hello', 'resize']);
  await server.close();
});

test('viewers_full_join_in_place_of_a_queued_exit_of_a_program_that_runs_again_brings_no_exit', async () => {
  const { server, t, send, feed } = await parkRig('respawn04');
  t.alwaysBlock = true;
  feed('A');
  server.recordExit(3);
  server.recordRespawn();
  expect(kinds(t)).toEqual(['binary']);
  send(`{"t":"resumefrom","offset":0,"mseq":0,"epoch":"${'f'.repeat(32)}"}`);
  await waitUntil(() => kinds(t).includes('seed'), 'full join');
  t.alwaysBlock = false;
  t.drainAll();
  expect(kinds(t)).toEqual(['binary', 'hello', 'profile', 'seed', 'binary']);
  expect(seedOf(t).mseq).toBe(1);

  // Nothing is owed, so the viewer can be parked.
  t.clear();
  send(PARK);
  feed('B');
  expect(collect(t)).toEqual([]);
  await server.close();
});

test('viewers_resume_from_before_the_end_that_needs_a_full_join_still_gets_the_exit', async () => {
  const { server } = await parkRig('deadjoin2');
  server.feed([{ kind: 'bytes', data: new Uint8Array(9 * MIB).fill(0x61) }]);
  server.recordExit(3);
  const away = new MockTransport();
  openViewer(server, away, 'v2', 'desktop', { offset: 0, mseq: 0, epoch: 'e'.repeat(32) });
  await waitUntil(() => kinds(away).includes('seed'), 'full join');
  expect(kinds(away)).toEqual(['hello', 'profile', 'seed', 'binary', 'exit']);
  expect(seedOf(away).mseq).toBe(0);
  await server.close();
});

test('viewers_no_screen_is_taken_while_a_reseed_rebuilds_the_twin_of_an_idle_pane', async () => {
  const { server, clock, seeds } = await parkRig('reseedidl');
  server.setTwinPaused(true);
  const t = new MockTransport();
  openViewer(server, t, 'v2');
  await clock.polled();
  expect(kinds(t)).toEqual([]);
  expect(seeds).toEqual([]);
  server.setTwinPaused(false);
  await waitUntil(() => kinds(t).includes('seed'), 'join after the reseed');
  expect(server.stats.joins).toBe(2);
  await server.close();
});

test('viewers_held_joins_keep_first_and_unparked_screens_waiting_and_answer_busy_at_the_deadline', async () => {
  const { server, t, send, clock, seeds } = await parkRig('holdjoin1');
  send(PARK);
  server.feed([{ kind: 'bytes', data: new Uint8Array(2 * MIB).fill(0x61) }]);
  server.holdJoins(true);
  const first = new MockTransport();
  openViewer(server, first, 'v2');
  send(UNPARK);
  // Past the point where a noisy pane is accepted: nothing about a held tap
  // is a matter of silence.
  clock.advance(1000);
  await clock.polled();
  expect(kinds(first)).toEqual([]);
  expect(collect(t)).toEqual([]);
  expect(seeds).toEqual([]);
  server.holdJoins(false);
  await waitUntil(() => kinds(first).includes('seed') && kinds(t).includes('seed'), 'both screens');
  expect(kinds(first)).toEqual(['hello', 'profile', 'seed', 'binary']);
  expect(kinds(t)).toEqual(['resize', 'seed', 'binary']);

  server.holdJoins(true);
  const late = new MockTransport();
  openViewer(server, late, 'v3');
  clock.advance(DEFAULT_JOIN_WAIT_MS);
  await waitUntil(() => late.closed, 'closed');
  expect(collect(late).map((f) => f.text)).toEqual([{ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }]);
  await server.close();
});

/** What the browser does with the frames: a seed resets the terminal and is
 * drawn like stream bytes. The reset leaves xterm's parser where it is. */
async function show(viewer: Twin, t: MockTransport): Promise<void> {
  for (const f of collect(t)) {
    if (f.text?.t === 'seed') viewer.reset();
    if (f.binary) await viewer.feed(f.binary.payload);
  }
  t.clear();
}

test('viewers_unpark_on_a_stream_that_stopped_inside_something_shows_the_screen_and_the_rest_once', async () => {
  const half = enc('│').subarray(0, 2);
  const rest = enc('│').subarray(2);
  const long = `${'x'.repeat(70)}\r\n`.repeat(20_000);
  expect(long.length).toBeGreaterThan(MIB);
  for (const dead of [false, true]) {
    const twin = makeTwin(80, 24);
    const viewer = makeTwin(80, 24);
    const clock = fakeClock();
    // Default seed maker: the screen comes from the twin.
    const server = new TapServer({ session: 'parkcut01', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, debugSink: () => {} });
    const feed = (b: Uint8Array | string) => server.feed([{ kind: 'bytes', data: typeof b === 'string' ? enc(b) : b }]);
    const sameScreen = async (what: string): Promise<void> => {
      await server.drainTwinQueue();
      expect({ dead, what, screen: viewer.serialize.serialize({ scrollback: 0 }) }).toEqual({ dead, what, screen: twin.serialize.serialize({ scrollback: 0 }) });
    };
    const t = new MockTransport();
    const conn = openViewer(server, t, 'v1');
    await waitUntil(() => kinds(t).includes('seed'), 'live');
    // Parked while its own parser is inside a title.
    feed(`start ${E}]2;half`);
    await show(viewer, t);
    sendText(server, conn, 'v1', PARK);
    feed(` a title\x07\r\n${long}tree `);
    feed(half);
    clock.advance(SYNC_STALL_MS);
    if (dead) server.recordExit(0);
    else sendText(server, conn, 'v1', UNPARK);
    await waitUntil(() => kinds(t).includes('seed'), 'screen');
    expect(kinds(t).filter((k) => k !== 'binary')).toEqual(dead ? ['resize', 'seed', 'exit'] : ['resize', 'seed']);
    const seed = seedOf(t);
    const bytes = Buffer.concat(collect(t).filter((f) => f.binary).map((f) => Buffer.from(f.binary!.payload)));
    expect(seed.offset).toBe(server.head);
    expect(bytes.length).toBe(seed.len);
    // The unfinished bytes close the seed, once.
    expect(Array.from(bytes.subarray(-2))).toEqual(Array.from(half));
    expect(bytes.subarray(0, -2).includes(Buffer.from(half))).toBe(false);
    await show(viewer, t);
    await sameScreen('after the unpark');

    // Parked again for a moment: neither the screen nor its end comes twice.
    sendText(server, conn, 'v1', PARK);
    sendText(server, conn, 'v1', UNPARK);
    expect(collect(t)).toEqual([]);
    // A resume from the offset of the seed brings only what came after it.
    feed(new Uint8Array([...rest, ...enc(' leaf')]));
    const back = new MockTransport();
    openViewer(server, back, 'v2', 'desktop', { offset: seed.offset, mseq: server.ring.lastMarkerSeq, epoch: 'e'.repeat(32) });
    expect(kinds(back)).toEqual(['hello', 'binary']);
    expect(binaries(back)).toEqual(binaries(t));
    await show(viewer, t);
    await sameScreen('after the rest');
    expect(viewer.serialize.serialize({ scrollback: 0 })).toContain('tree │ leaf');

    // A short absence that starts inside a character is a plain replay.
    feed(half);
    sendText(server, conn, 'v1', PARK);
    feed(new Uint8Array([...rest, ...enc(' end')]));
    sendText(server, conn, 'v1', UNPARK);
    expect(kinds(t)).toEqual(['binary', 'binary']);
    await show(viewer, t);
    await sameScreen('after the replay');
    await server.close();
    viewer.dispose();
    twin.dispose();
  }
});

test('viewers_output_fetched_at_the_end_reaches_live_parked_and_later_viewers_ahead_of_the_exit', async () => {
  const { server, t, send, feed } = await parkRig('catchup01');
  const live = new MockTransport();
  openViewer(server, live, 'v2');
  await waitUntil(() => kinds(live).includes('seed'), 'live viewer');
  live.clear();
  send(PARK);
  // The stream ends in the middle of a sequence that never comes.
  feed(`AB${E}[`);
  server.catchUp(enc('tail'), false);
  server.recordExit(3);
  const exit: ServerFrame = { t: 'exit', seq: 1, code: 3, offset: 6 };
  expect(binaries(live).map((b) => b.text).join('')).toBe('ABtail');
  expect(collect(live).at(-1)?.text).toEqual(exit);
  expect(binaries(t)).toEqual([{ offset: 0, text: 'ABtail' }]);
  expect(kinds(t)).toEqual(['binary', 'exit']);
  expect(collect(t)[1].text).toEqual(exit);

  const late = new MockTransport();
  openViewer(server, late, 'v3');
  await waitUntil(() => kinds(late).includes('seed'), 'late join');
  expect(seedOf(late)).toMatchObject({ offset: 6, mseq: 1 });
  expect(kinds(late)).toEqual(['hello', 'profile', 'seed', 'binary']);
  await server.close();
});

// The default seed maker and buildSeed used to know two history sizes only.
test('viewers_unparked_screen_from_a_real_twin_holds_the_newest_two_thousand_lines', async () => {
  const twin = makeTwin(120, 40);
  const clock = fakeClock();
  let held = 1;
  const server = new TapServer({ session: 'parkreal1', harness: 'omp', epoch: 'e'.repeat(32), twin, now: clock.now, quiesceMs: 0, joinWaitMs: 5000, stripPending: () => held });
  let text = '';
  for (let i = 0; i < 2500; i++) text += `L${String(i).padStart(5, '0')}\r\n`;
  server.feed([{ kind: 'bytes', data: enc(text) }]);
  const t = new MockTransport();
  const conn = openViewer(server, t, 'v1');
  sendText(server, conn, 'v1', PARK);
  held = 0;
  sendText(server, conn, 'v1', UNPARK);
  await waitUntil(() => kinds(t).includes('seed'), 'screen');
  const seed = binaries(t).map((b) => b.text).join('');
  expect(seed.length).toBe(seedOf(t).len);
  expect(seed).toContain('L02499');
  expect(seed).toContain('L00600');
  expect(seed).not.toContain('L00300');
  await server.close();
  twin.dispose();
});
