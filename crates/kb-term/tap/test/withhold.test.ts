// Withhold/route (T7 test 4): mouse enables, kitty keyboard, OSC 52,
// exhaustive split invariance. Byte-at-a-time machine, no timers.
import { test, expect } from 'bun:test';
import { Withholder } from '../src/withhold.ts';
import { cat, mulberry32 } from './helpers.ts';

const E = '\x1b';
const BEL = '\x07';
const ST = `${E}\\`;
const enc = (s: string) => new TextEncoder().encode(s);
const dec = (b: Uint8Array) => new TextDecoder().decode(b);

function run(data: Uint8Array, cuts: number[] = []): { out: Uint8Array; clipboards: { offset: number; data_b64: string }[] } {
  const w = new Withholder();
  const parts: Uint8Array[] = [];
  const clipboards: { offset: number; data_b64: string }[] = [];
  let p = 0;
  let head = 0;
  for (const c of [...cuts, data.length]) {
    const r = w.push(data.subarray(p, c), head);
    parts.push(r.bytes);
    head += r.bytes.length;
    clipboards.push(...r.clipboards);
    p = c;
  }
  const tail = w.flush();
  parts.push(tail.bytes);
  const total = parts.reduce((a, b) => a + b.length, 0);
  const out = new Uint8Array(total);
  let o = 0;
  for (const part of parts) {
    out.set(part, o);
    o += part.length;
  }
  return { out, clipboards };
}

const out = (s: string): string => dec(run(enc(s)).out);

test('withhold_removes_every_main_screen_mouse_enable', () => {
  for (const pm of [9, 1000, 1001, 1002, 1003, 1005, 1006, 1015, 1016]) {
    expect(out(`${E}[?${pm}h`)).toBe('');
    expect(out(`a${E}[?${pm}hb`)).toBe('ab');
  }
});

test('withhold_mixed_mouse_list_drops_only_mouse_params', () => {
  expect(out(`${E}[?1000;25h`)).toBe(`${E}[?25h`);
  expect(out(`${E}[?25;1002;7h`)).toBe(`${E}[?25;7h`);
});

test('withhold_mouse_resets_pass', () => {
  expect(out(`${E}[?1000l${E}[?1002l`)).toBe(`${E}[?1000l${E}[?1002l`);
});

test('withhold_alt_screen_passes_everything', () => {
  expect(out(`${E}[?1049h${E}[?1000h`)).toBe(`${E}[?1049h${E}[?1000h`);
  expect(out(`${E}[?47h${E}[?1002h`)).toBe(`${E}[?47h${E}[?1002h`);
  expect(out(`${E}[?1047h${E}[?9h`)).toBe(`${E}[?1047h${E}[?9h`);
});

test('withhold_leaving_alt_restores_main_screen_removal', () => {
  expect(out(`${E}[?1049h${E}[?1049l${E}[?1000h`)).toBe(`${E}[?1049h${E}[?1049l`);
  expect(out(`${E}[?1049h${E}[?1047l${E}[?1000h`)).toBe(`${E}[?1049h${E}[?1047l`);
});

test('withhold_removes_kitty_keyboard_push_pop_set', () => {
  expect(out(`${E}[>1u`)).toBe('');
  expect(out(`${E}[<u${E}[<1u`)).toBe('');
  expect(out(`${E}[=7;1u`)).toBe('');
  expect(out(`x${E}[>4u${E}[<2uy`)).toBe('xy');
});

test('withhold_keeps_kitty_enhancement_flags_byte_for_byte', () => {
  expect(out(`${E}[>4;2m`)).toBe(`${E}[>4;2m`);
  expect(out(`${E}[>4m${E}[>15m`)).toBe(`${E}[>4m${E}[>15m`);
});

test('withhold_osc52_is_rerouted_as_side_event', () => {
  const r = run(enc(`ab${E}]52;c;aGVsbG8=${BEL}cd${E}]52;p;V29ybGQh${ST}e`));
  expect(dec(r.out)).toBe('abcde');
  expect(r.clipboards).toEqual([
    { offset: 2, data_b64: 'aGVsbG8=' },
    { offset: 4, data_b64: 'V29ybGQh' },
  ]);
});

test('withhold_osc52_without_separator_passes_verbatim', () => {
  const s = `${E}]52;${BEL}x${E}]52${ST}`;
  expect(out(s)).toBe(s);
});

test('withhold_other_osc_passes_verbatim', () => {
  const s = `${E}]0;title${BEL}x${E}]8;;https://example.invalid/${ST}link${E}]8;;${ST}`;
  expect(out(s)).toBe(s);
});

test('withhold_osc52_over_1mib_dropped_with_stream_unchanged', () => {
  const big = new Uint8Array(2 * 1024 * 1024).fill(0x41);
  const head = enc(`${E}]52;c;`);
  const tail = enc(`${BEL}after`);
  const data = new Uint8Array(head.length + big.length + tail.length);
  data.set(head);
  data.set(big, head.length);
  data.set(tail, head.length + big.length);
  const r = run(data);
  expect(dec(r.out)).toBe('after');
  expect(r.clipboards).toEqual([]);
});

test('withhold_overcap_csi_passes_verbatim_even_with_mouse_param', () => {
  // Over-cap CSI passes verbatim, so the mouse enable inside it is NOT
  // filtered (brief rule 7 over-cap pass-through). A short sequence IS.
  const s = `${E}[?1000${';1'.repeat(40)}h`;
  expect(enc(s).length).toBeGreaterThan(64);
  expect(out(s)).toBe(s);
  expect(out(`${E}[?1000;1h`)).toBe(`${E}[?1h`);
});

test('withhold_sync_mode_tracking_passes_through', () => {
  const w = new Withholder();
  expect(w.syncOn).toBe(false);
  w.push(enc(`${E}[?2026h`));
  expect(w.syncOn).toBe(true);
  w.push(enc(`${E}[?2026l`));
  expect(w.syncOn).toBe(false);
  expect(out(`${E}[?2026h${E}[?2026l`)).toBe(`${E}[?2026h${E}[?2026l`);
});

// ---- stalled synchronized frame: the caller owns the clock, this stage ends the frame ----

const SYNC_END = `${E}[?2026l`;

test('withhold_stalled_sync_end_emits_one_reset_and_only_while_sync_is_on', () => {
  const w = new Withholder();
  // Sync off: there is no frame to end.
  expect(w.endStalledSync().length).toBe(0);
  // A frame's bytes are not held back: they are out before any end.
  expect(dec(w.push(enc(`${E}[?2026hFRAME`)).bytes)).toBe(`${E}[?2026hFRAME`);
  expect(w.syncOn).toBe(true);
  expect(w.pending()).toBe(0);
  expect(dec(w.endStalledSync())).toBe(SYNC_END);
  expect(w.syncOn).toBe(false);
  // Exactly once: a second end has nothing to emit.
  expect(w.endStalledSync().length).toBe(0);
  expect(w.flush().bytes.length).toBe(0);
});

test('withhold_late_producer_reset_after_a_stalled_end_passes_once_and_the_next_frame_is_normal', () => {
  const w = new Withholder();
  w.push(enc(`${E}[?2026hFRAME`));
  w.endStalledSync();
  // The producer's own reset arrives late: an ordinary redundant reset, out
  // once with the bytes around it and nothing replayed.
  expect(dec(w.push(enc(`tail${E}[?2026l`)).bytes)).toBe(`tail${SYNC_END}`);
  expect(w.syncOn).toBe(false);
  expect(w.endStalledSync().length).toBe(0);
  // The next frame opens and closes like any other.
  expect(dec(w.push(enc(`${E}[?2026hA`)).bytes)).toBe(`${E}[?2026hA`);
  expect(w.syncOn).toBe(true);
  expect(dec(w.push(enc(`B${E}[?2026l`)).bytes)).toBe(`B${SYNC_END}`);
  expect(w.syncOn).toBe(false);
  expect(w.endStalledSync().length).toBe(0);
});

test('withhold_stalled_sync_end_waits_while_an_unfinished_sequence_is_out', () => {
  // Each prefix leaves part of a sequence already emitted: a forwarded DCS,
  // a streamed OSC (both also with the ESC of their terminator held), an
  // over-cap CSI and an escape still waiting for its final byte (a charset
  // designation, also with a second intermediate, and with a C0 byte inside,
  // which executes and leaves the escape open). A reset spliced there would
  // cut the sequence. CAN and SUB end an open escape like a final byte.
  const overcap = `${E}[?1${';1'.repeat(40)}`;
  expect(enc(overcap).length).toBeGreaterThan(64);
  const cases: [string, string][] = [
    [`${E}Pq#0`, ST],
    [`${E}Pq#0${E}`, '\\'],
    [`${E}]0;ti`, BEL],
    [`${E}]0;ti${E}`, '\\'],
    [overcap, 'h'],
    [`${E}(`, 'B'],
    [`${E}( `, 'B'],
    [`${E}(\n`, 'B'],
    [`${E}(`, '\x18'],
    [`${E}(`, '\x1a'],
  ];
  for (const [open, close] of cases) {
    const w = new Withholder();
    w.push(enc(`${E}[?2026h${open}`));
    expect(w.endStalledSync().length).toBe(0);
    expect(w.syncOn).toBe(true);
    // Once the sequence is complete the frame can end.
    w.push(enc(close));
    expect(dec(w.endStalledSync())).toBe(SYNC_END);
    expect(w.syncOn).toBe(false);
  }
});

test('withhold_escape_waiting_for_its_final_byte_changes_no_output_byte', () => {
  // The machine remembers an escape whose intermediate is out (for the
  // stalled-frame end); what it emits is the same as before, at every cut.
  // An ESC inside the open escape starts a new sequence, judged as usual.
  // CAN, SUB and a C0 byte inside the open escape pass like any other byte.
  const data = enc(`a${E}(B${E}#8b${E}(${E}[?1000hc${E}(\x18d${E}(\x1ae${E}(\nBf${E}\x7fg`);
  const whole = dec(run(data).out);
  expect(whole).toBe(`a${E}(B${E}#8b${E}(c${E}(\x18d${E}(\x1ae${E}(\nBf${E}\x7fg`);
  for (let i = 0; i <= data.length; i++) {
    expect(dec(run(data, [i]).out)).toBe(whole);
  }
});

test('withhold_stalled_sync_end_lands_ahead_of_a_held_escape_which_is_still_judged_whole', () => {
  // A held partial CSI: none of its bytes are out, so the frame can end.
  const w = new Withholder();
  expect(dec(w.push(enc(`${E}[?2026h${E}[?10`)).bytes)).toBe(`${E}[?2026h`);
  const held = w.pending();
  expect(held).toBeGreaterThan(0);
  expect(dec(w.endStalledSync())).toBe(SYNC_END);
  expect(w.pending()).toBe(held);
  // The held bytes complete a main-screen mouse enable: withheld as ever.
  expect(dec(w.push(enc('00hX')).bytes)).toBe('X');

  // A collecting OSC 52 is still routed, at the offset the caller passes.
  const w2 = new Withholder();
  w2.push(enc(`${E}[?2026h${E}]52;c;aGk`));
  expect(dec(w2.endStalledSync())).toBe(SYNC_END);
  const r = w2.push(enc(`=${BEL}`), 100);
  expect(r.bytes.length).toBe(0);
  expect(r.clipboards).toEqual([{ offset: 100, data_b64: 'aGk=' }]);
});

test('withhold_flush_emits_held_partial_verbatim', () => {
  const w = new Withholder();
  w.push(enc(`ab${E}[?10`));
  expect(w.pending()).toBeGreaterThan(0);
  const tail = w.flush();
  expect(dec(tail.bytes)).toBe(`${E}[?10`);
});

test('withhold_flush_overcap_csi_adds_nothing', () => {
  // Over-cap bytes already streamed out; flush must not append a stray ESC[.
  const w = new Withholder();
  const part = `${E}[?1000${';1'.repeat(40)}`;
  const r = w.push(enc(part));
  expect(dec(r.bytes)).toBe(part);
  expect(w.flush().bytes.length).toBe(0);
});

test('withhold_flush_partial_osc52_passes_verbatim', () => {
  // Its docstring promises verbatim: a truncated OSC 52 is still held in
  // full and goes out as-is.
  const w = new Withholder();
  w.push(enc(`${E}]52;c;aGk`));
  expect(dec(w.flush().bytes)).toBe(`${E}]52;c;aGk`);
});

const SPLIT_CORPUS = `hi${E}[?1000hX${E}[?1000;25hY${E}[>1uZ${E}]52;c;aGk=${BEL}W${E}[?1049h${E}[?1000hV${E}[?1049l${E}[?2026h${E}[?2026l${E}[>4;2m${E}[?1000l${E}]0;title${BEL}end`;

test('withhold_exhaustive_1cut_splits_equal_unsplit', () => {
  const data = enc(SPLIT_CORPUS);
  const whole = run(data);
  for (let i = 0; i <= data.length; i++) {
    const r = run(data, [i]);
    expect(Array.from(r.out)).toEqual(Array.from(whole.out));
    expect(r.clipboards).toEqual(whole.clipboards);
  }
});

test('withhold_exhaustive_2cut_splits_equal_unsplit', () => {
  const data = enc(`a${E}[?1000h${E}[>1ub${E}]52;c;eA==${BEL}c${E}[?1049h${E}[?1002h${E}[?1049l`);
  const whole = run(data);
  for (let i = 0; i <= data.length; i++) {
    for (let j = i; j <= data.length; j++) {
      const r = run(data, [i, j]);
      expect(Array.from(r.out)).toEqual(Array.from(whole.out));
      expect(r.clipboards).toEqual(whole.clipboards);
    }
  }
});

test('withhold_large_mixed_stream_is_the_same_whole_bytewise_and_in_irregular_cuts', () => {
  // Every piece starts and ends in ground on the main screen, so the wanted
  // output of the whole stream is the pieces' wanted output joined.
  const same = (s: string): [Uint8Array, Uint8Array] => [enc(s), enc(s)];
  const raw = Uint8Array.from([0x80, 0x9b, 0xff, 0x00, 0x07, 0x18, 0x1a, 0xc2, 0x7f]);
  const osc52 = enc(`${E}]52;c;aGk=${BEL}`);
  const pieces: [Uint8Array, Uint8Array][] = [
    same('the quick brown fox jumps over the lazy dog\r\n'),
    same('x'.repeat(3000)),
    same('\u03c0 \u2500 \u65e5\u672c \u{1f600}\t|'),
    [raw, raw],
    same(`${E}[1;31mred${E}[0m`),
    same(`${E}(B${E}7`),
    same(`${E}]0;title${BEL}`),
    same(`${E}Pq#0;1~${ST}`),
    same(`${E}[?1${';1'.repeat(40)}h`),
    same(`${E}[?1049h${E}[?1000hALT${E}[?1049l`),
    same(`${E}[?2026hFRAME${E}[?2026l`),
    [enc(`${E}[?1000h`), enc('')],
    [enc(`${E}[?1000;25h`), enc(`${E}[?25h`)],
    [enc(`${E}[>1u`), enc('')],
    [osc52, enc('')],
    [enc(`${E}[3${E}[?1002h`), enc('')],
    [enc(`${E}[?10\x18`), enc('\x18')],
    [enc(`${E}${E}[0m`), enc(`${E}[0m`)],
    [enc(`${E}[1\n;2m`), enc(`\n${E}[1;2m`)],
    [enc(`${E}]0;a\tb${BEL}`), enc(`${E}]0;ab${BEL}`)],
  ];
  const r = mulberry32(0x3117);
  const input: Uint8Array[] = [];
  const wanted: Uint8Array[] = [];
  const clipboards: { offset: number; data_b64: string }[] = [];
  let head = 0;
  for (let n = 0; n < 1200; n++) {
    const [from, to] = pieces[n < pieces.length ? n : Math.floor(r() * pieces.length)];
    if (from === osc52) clipboards.push({ offset: head, data_b64: 'aGk=' });
    input.push(from);
    wanted.push(to);
    head += to.length;
  }
  const data = cat(input);
  const want = Buffer.from(cat(wanted));
  expect(data.length).toBeGreaterThan(100_000);

  const irregular: number[] = [];
  for (let p = 1; p < data.length; p += 1 + Math.floor(r() * (r() < 0.5 ? 7 : 5000))) irregular.push(p);
  const bytewise = Array.from({ length: data.length - 1 }, (_, i) => i + 1);
  for (const cuts of [[], bytewise, irregular]) {
    // `run` joins the results only after the last push, so a result that
    // pointed into a reused buffer would show up as wrong bytes here.
    const got = run(data, cuts);
    expect(want.equals(got.out)).toBe(true);
    expect(got.clipboards).toEqual(clipboards);
  }
}, 60_000);

test('withhold_aborted_sequences_do_not_leak', () => {
  // A CSI aborted by a new ESC is dropped; the new sequence is judged on
  // its own (mouse enable on the main screen is withheld).
  expect(out(`${E}[?10${E}[?1000h`)).toBe('');
  // CAN aborts the held sequence; the CAN itself passes.
  expect(out(`${E}[?10\x18${E}[?1000h`)).toBe('\x18');
});

// ---- FSR2: alt flag seeded from outside, and the alt-exit mouse reset ----

function runWith(opts: ConstructorParameters<typeof Withholder>[0], s: string): string {
  const w = new Withholder(opts);
  return dec(w.push(enc(s)).bytes) + dec(w.flush().bytes);
}

test('withhold_restart_on_an_alt_pane_keeps_the_mouse_enables_when_seeded', () => {
  // A tap (re)started while the pane is ALREADY on the alt screen never saw
  // the ?1049h: the fresh machine strips the app's re-enable as main-screen.
  expect(out(`${E}[?1000h${E}[?1006h`)).toBe('');
  // Seeded from tmux's alternate_on, the same bytes pass (alt passes all).
  expect(runWith({ alt: true }, `${E}[?1000h${E}[?1006h`)).toBe(`${E}[?1000h${E}[?1006h`);
  const w = new Withholder();
  expect(w.alt).toBe(false);
  w.setAlt(true);
  expect(w.alt).toBe(true);
  expect(dec(w.push(enc(`${E}[?1003h`)).bytes)).toBe(`${E}[?1003h`);
  // A leave-alt after the seed behaves like any other: main rules return.
  expect(dec(w.push(enc(`${E}[?1049l${E}[?1003h`)).bytes)).toBe(`${E}[?1049l`);
});

test('withhold_alt_exit_resets_mouse_only_when_asked_and_only_on_a_transition', () => {
  const reset = `${E}[?1000;1002;1003;1005;1006;1015;1016l`;
  // Default: byte-identical to before (no injected reset).
  expect(runWith({}, `${E}[?1049h${E}[?1000hA${E}[?1049l`)).toBe(`${E}[?1049h${E}[?1000hA${E}[?1049l`);
  // Opt-in: every leave-alt flavour is followed by the reset.
  for (const leave of ['?1049l', '?1047l', '?47l']) {
    expect(runWith({ resetMouseOnAltExit: true }, `${E}[?1049h${E}[?1000hA${E}[${leave}`)).toBe(
      `${E}[?1049h${E}[?1000hA${E}[${leave}${reset}`,
    );
  }
  // A leave with no enter seen (main screen) injects nothing; entering does not either.
  expect(runWith({ resetMouseOnAltExit: true }, `${E}[?1049l`)).toBe(`${E}[?1049l`);
  expect(runWith({ resetMouseOnAltExit: true }, `${E}[?1049h`)).toBe(`${E}[?1049h`);
  // A seeded alt flag makes the first leave a transition.
  expect(runWith({ alt: true, resetMouseOnAltExit: true }, `${E}[?1049l`)).toBe(`${E}[?1049l${reset}`);
});

test('withhold_alt_exit_reset_is_split_invariant', () => {
  const w0 = new Withholder({ resetMouseOnAltExit: true });
  const data = enc(`a${E}[?1049h${E}[?1000hb${E}[?1049lc${E}[?1000hd`);
  const whole = dec(w0.push(data).bytes) + dec(w0.flush().bytes);
  for (let i = 0; i <= data.length; i++) {
    const w = new Withholder({ resetMouseOnAltExit: true });
    const got = dec(w.push(data.subarray(0, i)).bytes) + dec(w.push(data.subarray(i)).bytes) + dec(w.flush().bytes);
    expect(got).toBe(whole);
  }
  // The main-screen enable after the exit is still withheld.
  expect(whole.endsWith('cd')).toBe(true);
});
