// Perf test (T3, spec 7): the production typed-array stripper with the byte fast
// path must sustain >= 30 MB/s on plain text (64 MiB), asserted below (the
// number[]-per-byte reference ran at 16.4 MB/s on CI). Harness-shaped (32 MiB)
// and injected (c) cases are recorded-only: on CI runners their per-byte
// cost through the full pipeline (4 DCS-tmux unwrap stages + C1 filter +
// query stripper) straddles the floor (observed 24.5-39 MB/s across runs),
// so asserting >= 30 there would be env-dependent flake; the Spec 7 hatch
// applies. Also asserts the hold-back memory bound: past a cap the sequence
// passes verbatim, so pending() stays bounded.
// The other stages every output byte passes (control decoder, graphics
// extraction, withholder, ground tracker) are recorded-only.
// This file is NOT part of the mutation run.
import { test, expect } from 'bun:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ControlDecoder } from '../src/decode.ts';
import { GraphicsExtractor } from '../src/graphics.ts';
import { GroundTracker } from '../src/ground.ts';
import { ImageStore } from '../src/imagestore.ts';
import { QueryStripper, DCS_CAP } from '../src/strip.ts';
import { Withholder } from '../src/withhold.ts';
import { E, enc, cat, mulberry32, metric, writeMetrics, harness } from './helpers.ts';

const MiB = 1024 * 1024;

function tileTo(base: Uint8Array, n: number): Uint8Array {
  const out = new Uint8Array(n);
  for (let o = 0; o < n; o += base.length) out.set(base.subarray(0, Math.min(base.length, n - o)), o);
  return out;
}

interface Stage {
  push(chunk: Uint8Array): unknown;
  flush?(): unknown;
}

function bench(data: Uint8Array, make: () => Stage = () => new QueryStripper(), step = 65536): number {
  // best of 3 runs, 64 KiB chunks unless the case asks for another size
  let best = 0;
  for (let runI = 0; runI < 3; runI++) {
    const s = make();
    const t0 = performance.now();
    for (let o = 0; o < data.length; o += step) s.push(data.subarray(o, Math.min(data.length, o + step)));
    s.flush?.();
    const ms = performance.now() - t0;
    const mbps = (data.length / MiB) / (ms / 1000);
    if (mbps > best) best = mbps;
  }
  return best;
}

test('throughput: plain asserted >= 30 MB/s; harness/injected recorded-only', () => {
  // (a) 64 MiB of plain printable text with \r\n
  const line = enc('the quick brown fox jumps over the lazy dog \r\n');
  const plain = tileTo(line, 64 * MiB);
  // digest to keep the buffer honest (and the bench from eliding work)
  let plainDigest = 0;
  for (let i = 0; i < plain.length; i += 4096) plainDigest = (plainDigest + plain[i]) | 0;
  expect(plainDigest).not.toBe(0x7fffffff);

  // (b) 32 MiB of fake_harness.py output
  const hbase = harness(7, 400);
  expect(hbase.length).toBeGreaterThan(1024);
  const harnessData = tileTo(hbase, 32 * MiB);

  // (c) (b) with a query injected every ~4 KiB (recorded, not asserted)
  const q = enc(`${E}[6n`);
  const r = mulberry32(0xbe17);
  const pieces: Uint8Array[] = [];
  let pos = 0;
  while (pos < harnessData.length) {
    const step = 4096 + Math.floor(r() * 256);
    pieces.push(harnessData.subarray(pos, Math.min(harnessData.length, pos + step)));
    pieces.push(q);
    pos += step;
  }
  const injected = cat(pieces);

  const plainMbps = bench(plain);
  const harnessMbps = bench(harnessData);
  const injectedMbps = bench(injected);
  metric('perf_plain_mbps', +plainMbps.toFixed(2));
  metric('perf_harness_mbps', +harnessMbps.toFixed(2));
  metric('perf_injected_mbps', +injectedMbps.toFixed(2));
  writeMetrics('perf');
  // plain throughput is asserted >= 30 MB/s (spec 7 (a); CI measures > 3000
  // MB/s via the fast path). Harness (b) and injected (c) are recorded-only
  // per the Spec 7 hatch: harness costs per byte go through 4 unwrap stages +
  // C1 + stripper and CI measured 38.6 MB/s on one run and 24.5 MB/s on the
  // next, i.e. the floor cannot be asserted without env-dependent flake.
  expect(plainMbps).toBeGreaterThanOrEqual(30);
  expect(harnessMbps).toBeGreaterThan(0);
  expect(injectedMbps).toBeGreaterThan(0);
}, 300000);

test('throughput of the other stages on plain and coloured text (recorded-only)', () => {
  const plain = tileTo(enc('the quick brown fox jumps over the lazy dog \r\n'), 16 * MiB);
  const coloured = tileTo(enc(`${E}[32mok${E}[0m the quick brown fox jumps over the lazy dog \u2500\u2500\r\n`), 16 * MiB);
  const outputLines = tileTo(enc('%output %0 \\033[32mok\\033[0m the quick brown fox jumps over the lazy dog\\015\\012\n'), 16 * MiB);
  // One read holding a whole scroll-back capture: 5 MiB of short reply lines.
  const capture = cat([enc('%begin 1 1 1\n'), tileTo(enc(`${'captured row '.repeat(7)}\n`), 5 * MiB)]);

  const dir = mkdtempSync(join(tmpdir(), 'kbt-perf-'));
  const results: Record<string, number> = {};
  try {
    const store = new ImageStore({ sessionDir: join(dir, 'sess') });
    results.perf_withhold_plain_mbps = bench(plain, () => new Withholder());
    results.perf_withhold_coloured_mbps = bench(coloured, () => new Withholder());
    results.perf_graphics_coloured_mbps = bench(coloured, () => new GraphicsExtractor(store));
    results.perf_ground_plain_mbps = bench(plain, () => new GroundTracker());
    results.perf_ground_coloured_mbps = bench(coloured, () => new GroundTracker());
    results.perf_decode_output_mbps = bench(outputLines, () => new ControlDecoder());
    results.perf_decode_capture_mbps = bench(capture, () => new ControlDecoder(), capture.length);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  for (const [name, mbps] of Object.entries(results)) {
    metric(name, +mbps.toFixed(2));
    expect(mbps).toBeGreaterThan(0);
  }
  writeMetrics('perf');
}, 300000);

test('memory bound: an unterminated DCS header past the cap passes, pending stays bounded', () => {
  const s = new QueryStripper();
  const hdr = cat([enc(`${E}P`), new Uint8Array(8 * MiB).fill(0x31)]); // ESC P 111... (no final)
  for (let o = 0; o < hdr.length; o += 65536) s.push(hdr.subarray(o, Math.min(hdr.length, o + 65536)));
  expect(s.pending()).toBeLessThanOrEqual(DCS_CAP + 2);
}, 300000);
