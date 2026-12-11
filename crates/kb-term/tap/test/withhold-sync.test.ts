// Chunk-boundary invariance of the synchronized-output flag (FLAKE-RS).
//
// `Withholder.syncOn` gates every join: a join is refused `busy` while it is
// true. A CI run showed the flag stuck true for ~50 s with the twin fully
// caught up. This pins the one hypothesis that can be checked without tmux:
// the production chain (QueryStripper -> GraphicsExtractor -> Withholder, the
// order `createTapStack` wires) must end with `syncOn === false` and emit the
// same bytes however the fake harness's output is cut into reads. The
// harness closes every sync frame with `?2026l`, so any chunking that leaves
// the flag set would be a parser defect.
import { test, expect, afterAll } from 'bun:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ImageStore } from '../src/imagestore.ts';
import { GraphicsExtractor, buildMediaStub } from '../src/graphics.ts';
import { QueryStripper } from '../src/strip.ts';
import { Withholder } from '../src/withhold.ts';
import { cat, eq, mulberry32, harness } from './helpers.ts';

const parent = mkdtempSync(join(tmpdir(), 'kbt-withhold-sync-'));
afterAll(() => rmSync(parent, { recursive: true, force: true }));

let runNo = 0;

/** Feed `input` cut at `cuts` (ascending, exclusive) through the real chain. */
function runChain(input: Uint8Array, cuts: number[]): { out: Uint8Array; syncOn: boolean; pending: number; syncSeen: boolean } {
  const store = new ImageStore({ sessionDir: join(parent, `r${runNo++}`), now: () => 1_000 });
  const gfx = new GraphicsExtractor(store);
  const strip = new QueryStripper();
  const w = new Withholder();
  const parts: Uint8Array[] = [];
  let syncSeen = false;
  const feed = (items: ReturnType<GraphicsExtractor['push']>): void => {
    for (const item of items) {
      let data: Uint8Array | null = null;
      if (item.kind === 'bytes') data = item.data;
      else if (item.kind === 'mediadef') data = buildMediaStub(item.mediaKind, item.sha256, item.len);
      if (data === null || data.length === 0) continue;
      parts.push(w.push(data).bytes);
      if (w.syncOn) syncSeen = true;
    }
  };
  let p = 0;
  for (const c of [...cuts, input.length]) {
    feed(gfx.push(strip.push(input.subarray(p, c))));
    p = c;
  }
  feed(gfx.push(strip.flush()));
  feed(gfx.flush());
  return { out: cat(parts), syncOn: w.syncOn, pending: w.pending(), syncSeen };
}

function indicesOf(hay: Uint8Array, needle: string): number[] {
  const n = Buffer.from(needle, 'latin1');
  const at: number[] = [];
  const b = Buffer.from(hay);
  for (let i = b.indexOf(n); i >= 0; i = b.indexOf(n, i + 1)) at.push(i);
  return at;
}

for (const seed of [1, 2, 3]) {
  test(`sync_flag_clears_for_every_cut_near_a_2026_toggle_seed_${seed}`, () => {
    const input = harness(seed, 64);
    const base = runChain(input, []);
    expect(base.syncSeen).toBe(true); // the fixture really toggles sync mode
    expect(base.syncOn).toBe(false);
    expect(base.pending).toBe(0);

    const toggles = [...indicesOf(input, '\x1b[?2026h'), ...indicesOf(input, '\x1b[?2026l')];
    expect(toggles.length).toBeGreaterThan(8);
    let cases = 0;
    for (const t of toggles) {
      // Every single cut from before the ESC to past the final byte.
      for (let k = Math.max(1, t - 3); k <= Math.min(input.length - 1, t + 12); k++) {
        const r = runChain(input, [k]);
        cases++;
        if (r.syncOn || r.pending !== 0 || !eq(r.out, base.out)) {
          throw new Error(`cut at ${k} (toggle at ${t}): syncOn=${r.syncOn} pending=${r.pending} sameBytes=${eq(r.out, base.out)}`);
        }
      }
    }
    expect(cases).toBeGreaterThan(100);
  }, 240_000);

  test(`sync_flag_clears_for_random_chunkings_seed_${seed}`, () => {
    const input = harness(seed, 64);
    const base = runChain(input, []);
    const r = mulberry32(0x2026 + seed);
    for (let n = 0; n < 60; n++) {
      const cuts: number[] = [];
      let pos = 0;
      // Mix tiny and large reads, the way a pty/pipe delivers them.
      while (true) {
        pos += 1 + Math.floor(r() * (r() < 0.5 ? 7 : 4096));
        if (pos >= input.length) break;
        cuts.push(pos);
      }
      const got = runChain(input, cuts);
      if (got.syncOn || got.pending !== 0 || !eq(got.out, base.out)) {
        throw new Error(`chunking #${n} (${cuts.length} cuts): syncOn=${got.syncOn} pending=${got.pending} sameBytes=${eq(got.out, base.out)}`);
      }
    }
  }, 240_000);
}
