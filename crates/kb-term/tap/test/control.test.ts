// Control-mode client tests (T5 tests 6-8). Unit level: a fake spawn whose
// stdout is pushed by hand, so no tmux runs.
import { test, expect } from 'bun:test';
import { CLIENT_GONE, Control, ControlError, THEME_BG, THEME_FG, attachArgv, colourReportCommands, continueCommand, exitEndsSession, PANES_SUBSCRIPTION, parseGridReply, parseLayoutChange, parsePaneStateReply, parseProgramState, pauseCommand, type ProgramState, type SpawnedProcess } from '../src/control.ts';
import { PAUSE_AFTER_SECS } from '../src/control.ts';

class FakeStdout implements AsyncIterable<Uint8Array> {
  private queue: Uint8Array[] = [];
  private waiter: ((v: IteratorResult<Uint8Array>) => void) | null = null;
  private ended = false;

  [Symbol.asyncIterator](): AsyncIterator<Uint8Array> {
    const self = this;
    return {
      next(): Promise<IteratorResult<Uint8Array>> {
        if (self.queue.length > 0) return Promise.resolve({ value: self.queue.shift()!, done: false });
        if (self.ended) return Promise.resolve({ value: undefined, done: true });
        return new Promise((resolve) => {
          self.waiter = resolve;
        });
      },
    };
  }

  /** The process died: its pipe closes. */
  end(): void {
    this.ended = true;
    this.waiter?.({ value: undefined, done: true });
    this.waiter = null;
  }

  push(chunk: string): void {
    const bytes = new TextEncoder().encode(chunk);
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
  failWrites = false;
  fn = (argv: string[]): SpawnedProcess => {
    this.argv = argv;
    return {
      stdin: {
        write: (d: string) => {
          if (this.failWrites) throw new Error('EPIPE');
          this.writes.push(d);
          return d.length;
        },
      },
      stdout: this.stdout,
      kill: () => {
        this.killed = true;
      },
    };
  };
}

const enc = (s: string): string => s;

async function start(fake: FakeSpawn): Promise<Control> {
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn });
  const starting = c.start();
  // pause-after is written at spawn (control mode emits %begin/%end only for
  // client-issued commands; there is no attach ack). Mirror real tmux
  // numbering: the attach block (num 0), the pause-after block (num 1) and
  // the pane-state subscription's block.
  fake.stdout.push(enc('%begin 1000 0 0\n%end 1000 0 0\n'));
  fake.stdout.push(enc('%begin 1000 1 1\n%end 1000 1 1\n'));
  fake.stdout.push(enc('%begin 1001 1 1\n%end 1001 1 1\n'));
  await starting;
  return c;
}

/** Let the read loop consume pushed lines. */
/** Poll until cond() holds (or the deadline passes). */
async function waitFor(cond: () => boolean): Promise<void> {
  const deadline = Date.now() + 2000;
  while (!cond()) {
    if (Date.now() > deadline) throw new Error('waitFor timed out');
    await new Promise<void>((r) => setImmediate(r));
  }
}

test('attach_uses_ignore_size_and_the_configured_tmux_bin', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  expect(fake.argv).toEqual(['/fake/tmux-3.7c', '-S', '/tmp/s.sock', '-C', 'attach', '-f', 'ignore-size', '-t', 's1']);
  expect(fake.argv).toEqual(attachArgv('/fake/tmux-3.7c', '/tmp/s.sock', 's1'));
  c.stop();
});

test('attach_sets_pause_after_20', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  expect(PAUSE_AFTER_SECS).toBe(20);
  const joined = fake.writes.join('');
  expect(joined).toContain('refresh-client -f pause-after=20');
  c.stop();
});

test('colour_report_commands_are_the_fixed_theme_osc_replies', () => {
  const esc = String.fromCharCode(27);
  const bel = String.fromCharCode(7);
  expect(colourReportCommands('%0')).toEqual([
    `refresh-client -r '%0:${esc}]10;rgb:d4d4/d4d4/d4d4${bel}'`,
    `refresh-client -r '%0:${esc}]11;rgb:1e1e/1e1e/1e1e${bel}'`,
  ]);
  // The colours equal the fixed kb theme (T9 responder defaults).
  expect(THEME_FG).toBe('#d4d4d4');
  expect(THEME_BG).toBe('#1e1e1e');
});

test('attach_reports_theme_colours_right_after_pause_after', async () => {
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn, paneId: '%0' });
  const starting = c.start();
  fake.stdout.push(enc('%begin 1000 0 0\n%end 1000 0 0\n'));
  fake.stdout.push(enc('%begin 1000 1 1\n%end 1000 1 1\n'));
  fake.stdout.push(enc('%begin 1000 2 1\n%end 1000 2 1\n'));
  await starting;
  const esc = String.fromCharCode(27);
  const bel = String.fromCharCode(7);
  expect(fake.writes.join('')).toBe(
    'refresh-client -f pause-after=20\n' +
      `refresh-client -r '%0:${esc}]10;rgb:d4d4/d4d4/d4d4${bel}'\n` +
      `refresh-client -r '%0:${esc}]11;rgb:1e1e/1e1e/1e1e${bel}'\n` +
      `${PANES_SUBSCRIPTION}\n`,
  );
  c.stop();
});

test('attach_without_pane_id_sends_no_colour_report', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  expect(fake.writes.join('')).not.toContain('refresh-client -r');
  c.stop();
});

test('attach_rejects_a_non_pane_pane_id', async () => {
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn, paneId: '0;rm' });
  await expect(c.start()).rejects.toThrow('invalid pane id');
});

test('control_parses_begin_end_blocks_and_interleaved_output', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const outputs: { pane: string; bytes: Uint8Array }[] = [];
  c.onOutput((pane, bytes) => outputs.push({ pane, bytes }));
  const done = c.cmd('capture-pane -p -t %0');
  fake.stdout.push(enc('%begin 2000 2 1\n'));
  fake.stdout.push(enc('line-one\n'));
  fake.stdout.push(enc('line-two\n'));
  fake.stdout.push(enc('%end 2000 2 1\n'));
  const lines = await done;
  expect(lines).toEqual(['line-one', 'line-two']);
  // %output is a NOTIFICATION line: it belongs outside reply blocks, so it
  // arrives after the block closes and flows to onOutput with octal decoded.
  // The wire value carries the newline as octal `\012` (tmux octal-escapes
  // control bytes; the decoder's `\n` is literal backslash-n, not an escape)
  // and the line itself ends with a separate real newline terminator.
  fake.stdout.push(enc('%output %0 hello\\033[31mworld\\012\n'));
  await waitFor(() => outputs.length === 1);
  expect(outputs.length).toBe(1);
  expect(outputs[0].pane).toBe('%0');
  expect(outputs[0].bytes).toEqual(new TextEncoder().encode('hello\x1b[31mworld\n'));
  c.stop();
});

test('control_error_block_rejects_the_command', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const done = c.cmd('refresh-client -A %0:continue');
  fake.stdout.push(enc('%begin 3000 2 1\n'));
  fake.stdout.push(enc('parse failed\n'));
  fake.stdout.push(enc('%error 3000 2 1\n'));
  await expect(done).rejects.toBeInstanceOf(ControlError);
  try {
    await done;
  } catch (err) {
    expect((err as Error).message).toContain('parse failed');
  }
  c.stop();
});

test('extended_output_data_is_after_first_colon_space', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const got: { bytes: Uint8Array; ageMs?: number }[] = [];
  c.onOutput((_pane, bytes, ageMs) => got.push({ bytes, ageMs }));
  // The value is the data after the FIRST " : " in the line, so the "a" in
  // the header slot is not part of the value and the second " : " stays.
  fake.stdout.push(enc('%extended-output %0 42 a : 1 : tail\n'));
  await waitFor(() => got.length === 1);
  expect(got.length).toBe(1);
  expect(got[0].ageMs).toBe(42);
  expect(got[0].bytes).toEqual(new TextEncoder().encode('1 : tail'));
  c.stop();
});

test('octal_escapes_decode', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const got: Uint8Array[] = [];
  c.onOutput((_pane, bytes) => got.push(bytes));
  fake.stdout.push(enc('%output %0 \\033[?2026h\\134x\\007\n'));
  await waitFor(() => got.length === 1);
  expect(got.length).toBe(1);
  expect(got[0]).toEqual(new TextEncoder().encode('\x1b[?2026h\\x\x07'));
  c.stop();
});

test('pause_sends_quoted_continue_then_reseeds', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const writesBefore: number[] = [];
  c.onPause(() => {
    writesBefore.push(fake.writes.length);
    // mimic the reseed opening: A/capture/B batch written AFTER the continue.
    // Replies never arrive in this unit test, so consume the rejections that
    // stop() raises later (a connection-close rejection, not a test error).
    for (const p of c.write([`display-message -p -t %0 'A #{history_size}'`, `capture-pane -p -e -J -S - -t %0`, `display-message -p -t %0 'B #{history_size}'`])) p.catch(() => {});
  });
  fake.stdout.push(enc('%pause %0\n'));
  // Wait until the continue AND the handler's reseed batch have been written
  // (pause-after, continue, batch = 3 stdin writes).
  await waitFor(() => fake.writes.length >= 3);
  const all = fake.writes.join('');
  const continueLine = "refresh-client -A '%0:continue'";
  expect(all).toContain(continueLine);
  expect(continueCommand('%0')).toBe(continueLine);
  expect(all.indexOf(continueLine)).toBeLessThan(all.indexOf("display-message -p -t %0 'A"));
  // the unquoted form must never be emitted (it %errors with parse).
  expect(all).not.toContain('refresh-client -A %0:continue\n');
  // the pause handler ran after the continue was already written.
  expect(writesBefore[0]).toBeGreaterThanOrEqual(2);
  c.stop();
});

test('pause_sends_quoted_pause', () => {
  const line = "refresh-client -A '%0:pause'";
  expect(pauseCommand('%0')).toBe(line);
  // the unquoted form fails with a %error parse (same rule as continue).
  expect(line).not.toContain('refresh-client -A %0:pause');
});

test('exit_reasons_tell_a_gone_session_from_a_dropped_client', () => {
  for (const gone of ['', 'server exited unexpectedly', 'server exited']) expect(exitEndsSession(gone)).toBe(true);
  for (const dropped of ['too far behind', 'access not allowed']) expect(exitEndsSession(dropped)).toBe(false);
});

// ---------------------------------------------------------------------------
// The program's end: reports recorded from tmux 3.7c and 3.8a (the same bytes)
// ---------------------------------------------------------------------------

const report = (value: string): string => `%subscription-changed kb-panes $0 - - - : ${value}`;

test('parse_program_state_reads_dead_with_a_code_dead_by_a_signal_and_alive', () => {
  expect(parseProgramState(report('%0 0 ;'))).toEqual({ dead: false });
  expect(parseProgramState(report('%0 1 3;'))).toEqual({ dead: true, code: 3, pane: '%0' });
  expect(parseProgramState(report('%0 1 0;'))).toEqual({ dead: true, code: 0, pane: '%0' });
  // kill -9: tmux has no exit status.
  expect(parseProgramState(report('%0 1 ;'))).toEqual({ dead: true, code: null, pane: '%0' });
});

test('parse_program_state_one_live_pane_keeps_the_terminal_alive', () => {
  expect(parseProgramState(report('%0 0 ;%1 1 6;'))).toEqual({ dead: false });
  expect(parseProgramState(report('%0 1 5;%1 1 6;%2 0 ;'))).toEqual({ dead: false });
  // All dead: the code of the pane the terminal was launched with, whatever
  // the layout order and however many digits its id has. No single pane holds
  // the terminal's screen.
  expect(parseProgramState(report('%10 1 6;%9 1 5;'))).toEqual({ dead: true, code: 5, pane: null });
});

test('parse_program_state_ignores_every_other_line', () => {
  for (const line of [
    '',
    '%subscription-changed other $0 - - - : %0 1 3;',
    '%subscription-changed kb-panes $0 - - - : ',
    '%subscription-changed kb-panes $0 - - -',
    report('%0 1 3'),
    report('%0 2 3;'),
    report('%0 1 3;junk'),
    report('junk%0 1 3;'),
    '%window-renamed @0 sleep',
  ]) {
    expect(parseProgramState(line)).toBeNull();
  }
});

test('program_reports_reach_on_program_when_split_across_chunks', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const seen: ProgramState[] = [];
  c.onProgram((s) => seen.push(s));
  fake.stdout.push(enc('%output %0 bye\n%subscription-chan'));
  fake.stdout.push(enc('ged kb-panes $0 - - - : %0 '));
  fake.stdout.push(enc('1 3'));
  fake.stdout.push(enc(';\n'));
  await waitFor(() => seen.length > 0);
  expect(seen).toEqual([{ dead: true, code: 3, pane: '%0' }]);
  c.stop();
});

// A reseed notes the stream position of its capture when the reply closes:
// output behind that reply in the same read is not in the capture.
test('a_reply_reaches_its_waiter_before_the_output_behind_it_in_the_same_read', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const order: string[] = [];
  c.onOutput((_pane, bytes) => order.push(Buffer.from(bytes).toString('latin1')));
  const [good, bad] = c.write(['display-message -p x', 'nonsense']);
  void good.then(() => order.push('<reply>'));
  bad.catch(() => order.push('<error>'));
  fake.stdout.push(enc('%output %0 one\n%begin 1000 2 1\nx\n%end 1000 2 1\n%output %0 two\n%begin 1000 3 1\nunknown command\n%error 1000 3 1\n%output %0 three\n'));
  await waitFor(() => order.length === 5);
  expect(order).toEqual(['one', '<reply>', 'two', '<error>', 'three']);
  c.stop();
});

test('a_control_process_that_ends_without_an_exit_line_is_a_lost_client', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const reasons: string[] = [];
  c.onExit((r) => reasons.push(r));
  const waiting = c.cmd('display-message -p x');
  fake.stdout.end();
  await expect(waiting).rejects.toThrow('control process exited');
  await waitFor(() => reasons.length > 0);
  expect(reasons).toEqual([CLIENT_GONE]);
  expect(exitEndsSession(CLIENT_GONE)).toBe(false);
  // A process that only closed its pipe is not left behind, and no later
  // command waits for an answer that cannot come.
  expect(fake.killed).toBe(true);
  await expect(c.cmd('display-message -p y')).rejects.toThrow('not started');
});

test('an_end_explained_by_an_exit_line_or_by_stop_is_reported_once_or_not_at_all', async () => {
  const told = new FakeSpawn();
  const c = await start(told);
  const reasons: string[] = [];
  c.onExit((r) => reasons.push(r));
  const waiting = c.cmd('display-message -p x');
  told.stdout.push(enc('%exit too far behind\n'));
  told.stdout.end();
  await expect(waiting).rejects.toThrow('control process exited');
  expect(reasons).toEqual(['too far behind']);

  const stopped = new FakeSpawn();
  const s = await start(stopped);
  s.onExit((r) => reasons.push(r));
  const pending = s.cmd('display-message -p x');
  s.stop();
  stopped.stdout.end();
  await expect(pending).rejects.toThrow('control process exited');
  await new Promise<void>((r) => setImmediate(r));
  expect(reasons).toEqual(['too far behind']);
});

test('a_tmux_that_refuses_the_subscription_still_starts', async () => {
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn });
  const starting = c.start();
  fake.stdout.push(enc('%begin 1000 1 1\n%end 1000 1 1\n'));
  fake.stdout.push(enc('%begin 1000 2 1\ncommand refresh-client: unknown flag -B\n%error 1000 2 1\n'));
  await starting;
  await waitFor(() => c.lastError !== null);
  expect(c.lastError?.message).toContain('unknown flag -B');
  // The refused line kept its own reply block: the next command gets its own.
  const next = c.cmd('display-message -p x');
  fake.stdout.push(enc('%begin 1000 3 1\nx\n%end 1000 3 1\n'));
  expect(await next).toEqual(['x']);
  c.stop();
});

test('control_fire_and_forget_block_does_not_steal_tracked_pending', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  // start()'s pause-after (fire-and-forget) was already answered by the
  // helper's num-1 block. A %pause makes control write the (fire-and-forget)
  // continue, which owns a Pending exactly like any tracked command: its
  // %begin/%end block (num 2) must resolve only its own promise, never the
  // cmd issued after it (num 3).
  fake.stdout.push(enc('%pause %0\n'));
  await waitFor(() => fake.writes.length >= 2);
  const done = c.cmd("display-message -p -t %0 'A #{history_size}'");
  fake.stdout.push(enc('%begin 5000 2 1\n%end 5000 2 1\n'));
  fake.stdout.push(enc('%begin 5000 3 1\nA 3 5 0\n%end 5000 3 1\n'));
  const lines = await done;
  expect(lines).toEqual(['A 3 5 0']);
  c.stop();
});

test('control_pause_with_invalid_pane_sends_no_continue', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  await waitFor(() => fake.writes.length >= 1); // pause-after from start()
  fake.stdout.push(enc('%pause %0;send-keys\n'));
  // Let the read loop dispatch it; only the pause-after write exists.
  await new Promise<void>((r) => setImmediate(r));
  await new Promise<void>((r) => setImmediate(r));
  const all = fake.writes.join('');
  expect(all).not.toContain('continue');
  c.stop();
});

test('control_dispatch_error_is_recorded_and_loop_continues', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  c.onOutput(() => {
    throw new Error('handler boom');
  });
  fake.stdout.push(enc('%output %0 first\n'));
  await waitFor(() => c.lastError !== null);
  expect(c.lastError?.message).toBe('handler boom');
  // The loop did not die on the throwing handler: on the SAME client a later
  // command still dispatches and resolves with its own replies.
  const done = c.cmd('capture-pane -p -t %0');
  fake.stdout.push(enc('%begin 6000 2 1\nline-one\n%end 6000 2 1\n'));
  expect(await done).toEqual(['line-one']);
  c.stop();
});
test('control_start_acks_pause_after_with_no_initial_begin', async () => {
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn });
  const starting = c.start();
  // control mode emits no %begin for the attach itself: pause-after must be
  // written WITHOUT waiting for any block first.
  await waitFor(() => fake.writes.length >= 1);
  expect(fake.writes.join('')).toContain('refresh-client -f pause-after=20');
  // pause-after's own block (num 0) then acks start().
  fake.stdout.push(enc('%begin 7000 0 1\n%end 7000 0 1\n'));
  await starting;
  c.stop();
});

test('control_cmd_before_start_rejects_without_orphaning', async () => {
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn });
  // Not started: cmd/write must return a rejected PROMISE (so .catch()
  // callers see it -- a synchronous throw would escape .catch()), and no
  // Pending may be left orphaned.
  const err = await c.cmd('display-message -p -t %0 x').then(() => null, (e: unknown) => e);
  expect(err).toBeInstanceOf(Error);
  expect((err as Error).message).toBe('control client not started');
  const errs = await Promise.all(
    c.write(['one', 'two']).map((q) => q.then(() => null, (e: unknown) => e)),
  );
  expect(errs.every((e) => e instanceof Error && (e as Error).message === 'control client not started')).toBe(true);
  // The rejected calls never reached the fake's stdin.
  expect(fake.writes.length).toBe(0);
  // A subsequent real start is unaffected: an orphaned Pending would
  // consume the pause-after %begin block and start() would hang.
  const starting = c.start();
  fake.stdout.push(enc('%begin 1000 0 0\n%end 1000 0 0\n'));
  fake.stdout.push(enc('%begin 1000 1 1\n%end 1000 1 1\n'));
  await starting;
  expect(fake.writes.length).toBe(1);
  c.stop();
});

test('control_pause_continue_failure_still_runs_handlers', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  // Make stdin writes throw (e.g. a broken pipe): the %pause continue
  // must not silence onPause.
  fake.failWrites = true;
  let paused = 0;
  c.onPause(() => {
    paused++;
  });
  fake.stdout.push(enc('%pause %0\n'));
  await waitFor(() => paused === 1);
  expect(c.lastError).not.toBeNull();
  fake.failWrites = false;
  c.stop();
});

test('command_builders_reject_invalid_pane_ids', () => {
  expect(() => continueCommand('%0')).not.toThrow();
  expect(() => pauseCommand('%0')).not.toThrow();
  expect(() => continueCommand('bogus')).toThrow('invalid pane id');
  expect(() => pauseCommand('%')).toThrow('invalid pane id');
  expect(() => continueCommand('%0;send-keys')).toThrow('invalid pane id');
  expect(() => pauseCommand('')).toThrow('invalid pane id');
});

test('attach_argv_rejects_empty_and_nul_arguments', () => {
  expect(() => attachArgv('/t', '/s', 's1')).not.toThrow();
  expect(() => attachArgv('', '/s', 's1')).toThrow('invalid tmuxBin');
  expect(() => attachArgv('/t', '', 's1')).toThrow('invalid socketPath');
  expect(() => attachArgv('/t', '/s', '')).toThrow('invalid sessionName');
  expect(() => attachArgv('/t', '/s\0x', 's1')).toThrow('invalid socketPath');
});

// ---------------------------------------------------------------------------
// FUATTACH: the window size reaches the tap (take-size = tmux resize-window)
// ---------------------------------------------------------------------------

test('parse_layout_change_reads_the_visible_layout_size_and_rejects_the_rest', () => {
  // A single pane: layout and visible layout agree.
  expect(parseLayoutChange('%layout-change @0 a9fd,160x30,0,0,0 a9fd,160x30,0,0,0 *')).toEqual({ cols: 160, rows: 30 });
  // The visible layout (zoomed window) wins over the full layout.
  expect(parseLayoutChange('%layout-change @1 aaaa,100x40,0,0,0 bbbb,80x20,0,0,0 *')).toEqual({ cols: 80, rows: 20 });
  // A split layout still starts with the window size.
  expect(parseLayoutChange('%layout-change @1 aaaa,200x50,0,0{100x50,0,0,0,99x50,101,0,1} aaaa,200x50,0,0{100x50,0,0,0,99x50,101,0,1}')).toEqual({ cols: 200, rows: 50 });
  // An older tmux names only one layout.
  expect(parseLayoutChange('%layout-change @0 a9fd,160x30,0,0,0')).toEqual({ cols: 160, rows: 30 });
  // Anything else, and anything out of bounds, is not a size.
  expect(parseLayoutChange('%output %0 hello')).toBeNull();
  expect(parseLayoutChange('%layout-change @0 nonsense')).toBeNull();
  expect(parseLayoutChange('%layout-change @0 a9fd,0x30,0,0,0 a9fd,0x30,0,0,0')).toBeNull();
  expect(parseLayoutChange('%layout-change @0 a9fd,1001x30,0,0,0 a9fd,1001x30,0,0,0')).toBeNull();
  expect(parseLayoutChange('')).toBeNull();
});

test('parse_grid_reply_reads_a_display_message_size_line', () => {
  expect(parseGridReply('201 48')).toEqual({ cols: 201, rows: 48 });
  expect(parseGridReply(' 80 24 ')).toEqual({ cols: 80, rows: 24 });
  expect(parseGridReply('0 24')).toBeNull();
  expect(parseGridReply('80x24')).toBeNull();
  expect(parseGridReply('')).toBeNull();
});

test('a_layout_change_notification_reaches_on_layout_and_query_grid_reads_the_size', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const seen: Array<{ cols: number; rows: number }> = [];
  c.onLayout((g) => seen.push(g));
  // Interleaved with pane output, like tmux sends it.
  fake.stdout.push(enc('%output %0 hi\n%layout-change @0 a9fd,160x30,0,0,0 a9fd,160x30,0,0,0 *\n%layout-change @0 zz\n'));
  await waitFor(() => seen.length > 0);
  await new Promise<void>((r) => setImmediate(r));
  expect(seen).toEqual([{ cols: 160, rows: 30 }]);

  const q = c.queryGrid();
  expect(fake.writes[fake.writes.length - 1]).toBe("display-message -p '#{window_width} #{window_height}'\n");
  fake.stdout.push(enc('%begin 1001 2 1\n201 48\n%end 1001 2 1\n'));
  expect(await q).toEqual({ cols: 201, rows: 48 });
  c.stop();
});

test('a_flags_0_block_is_never_paired_with_a_pending_command', async () => {
  // Real tmux 3.7c opens a flags-0 block for the attach itself. It can
  // arrive after the tap has queued pause-after AND a display-message, so
  // pairing blocks positionally hands the pause-after reply to the size
  // query (a null size, so a launched-at-201x48 pane stayed 120x40).
  const fake = new FakeSpawn();
  const c = new Control({ tmuxBin: '/fake/tmux-3.7c', socketPath: '/tmp/s.sock', sessionName: 's1', spawn: fake.fn });
  const starting = c.start();
  const q = c.queryGrid();
  fake.stdout.push(enc('%begin 1000 0 0\n%end 1000 0 0\n'));
  fake.stdout.push(enc('%begin 1000 1 1\n%end 1000 1 1\n'));
  fake.stdout.push(enc('%begin 1001 1 1\n%end 1001 1 1\n'));
  fake.stdout.push(enc('%begin 1000 2 1\n201 48\n%end 1000 2 1\n'));
  await starting;
  expect(await q).toEqual({ cols: 201, rows: 48 });
  // A following command still gets its own reply.
  const next = c.cmd('display-message -p x');
  fake.stdout.push(enc('%begin 1000 3 1\nx\n%end 1000 3 1\n'));
  expect(await next).toEqual(['x']);
  c.stop();
});

test('a_stray_block_mid_stream_does_not_shift_a_reseed_style_batch', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const [a, cap, b] = c.write(['display-message -p A', 'capture-pane -p -e -t %0', 'display-message -p B']);
  // A notification-style flags-0 block (with body text) lands in the middle.
  fake.stdout.push(enc('%begin 8000 9 0\nstray-body\n%end 8000 9 0\n'));
  fake.stdout.push(enc('%begin 8000 10 1\nA-reply\n%end 8000 10 1\n'));
  fake.stdout.push(enc('%begin 8000 11 1\ncap-1\ncap-2\n%end 8000 11 1\n'));
  fake.stdout.push(enc('%begin 8000 12 1\nB-reply\n%end 8000 12 1\n'));
  expect(await a).toEqual(['A-reply']);
  expect(await cap).toEqual(['cap-1', 'cap-2']);
  expect(await b).toEqual(['B-reply']);
  c.stop();
});

test('a_begin_block_with_non_numeric_flags_is_tracked_but_never_consumes_a_pending', async () => {
  const fake = new FakeSpawn();
  const c = await start(fake);
  const a = c.cmd('display-message -p A');
  // Non-numeric flags: parseInt gives NaN. The block is the open block (its
  // lines are dropped) and the queued Pending stays queued.
  fake.stdout.push(enc('%begin 8100 20 x\nstray-x\n%end 8100 20 x\n'));
  fake.stdout.push(enc('%begin 8100 21 1\nA-reply\n%end 8100 21 1\n'));
  expect(await a).toEqual(['A-reply']);
  const b = c.cmd('display-message -p B');
  fake.stdout.push(enc('%begin 8100 22 zz\nstray-zz\n%end 8100 22 zz\n'));
  fake.stdout.push(enc('%begin 8100 23 1\nB-reply\n%end 8100 23 1\n'));
  expect(await b).toEqual(['B-reply']);
  c.stop();
});

test('parse_pane_state_reply_knows_the_screen_in_use_and_a_blank_pane', () => {
  expect(parsePaneStateReply('%3 1 40', ['ui'])).toEqual({ pane: '%3', alt: true, blank: false });
  // Blank: a main screen with neither text nor history. An empty alternate
  // screen still has modes to take over.
  expect(parsePaneStateReply(' %12 0 0 ', ['', '  '])).toEqual({ pane: '%12', alt: false, blank: true });
  expect(parsePaneStateReply('%3 0 0', ['', 'x'])?.blank).toBe(false);
  expect(parsePaneStateReply('%3 0 7', [''])?.blank).toBe(false);
  expect(parsePaneStateReply('%3 1 0', [''])?.blank).toBe(false);
  for (const bad of ['', '3 1 0', '%3', '%3 1', '%3 2 0', '%3 1 0 extra', '%x 1 0', '%3; rm 1 0']) {
    expect(parsePaneStateReply(bad, [])).toBeNull();
  }
});
