// kb-tap entrypoint (T7): `--session <id> --run-dir <dir> --harness <h>
// --cols <n> --rows <n> --bound-sid <sid> --pane-id <%N>`.
//
// Production wiring (integration audit F1/F7/F8): the control-mode client
// feeds per-pane QueryStrippers, which feed the GraphicsExtractor, which
// feeds TapServer (ring + twin + fan-out). The runner's launch gate waits
// for exactly this control client (`wait_for_control_client`); without this
// wiring no client ever appears and every launch times out. A single
// ControlDecoder lives inside Control (decoded onOutput bytes) — the raw-line
// TapPipeline facade is NOT wired here, it would double-decode.
// Reseed: onPause pauses the TapServer's twin feed, runs the Reseeder
// against the same twin, then resumes (viewers.ts setTwinPaused, audit F4).
// Program end: the viewers get one `exit` frame when every pane is dead or
// the session is gone. tmux drops output its control client has not read when
// a pane closes, but the dead pane keeps it: before the frame, the pane is
// captured into a second twin, and the stream gets what the live twin lacks
// (nothing when the screens agree). A control client that is lost while the
// session lives on, with or without a `%exit`, is no end: the process exits
// with an error and its supervisor starts a new tap (kb-tap@.service,
// Restart=on-failure), which viewers join afresh.
//
// `--version` prints `kb-tap <build stamp>`; `--pins` prints the tap's
// pinned @xterm dependency set as a JSON map for kb-term doctor's probe.
// Without --session (and without an info flag) it prints the placeholder
// line (the term-tap lane's compile smoke expects exactly that output from
// a bare run).
import { randomUUID } from 'node:crypto';
import { join as pathJoin } from 'node:path';
import { Control, exitEndsSession, PANE_ID_RE, type SpawnFn } from './control.ts';
import { GraphicsExtractor } from './graphics.ts';
import { makeTwin, type Twin } from './twin.ts';
import { TapServer } from './viewers.ts';
import { CATCH_UP_LINES, catchUpBytes, COMPARED_SCREENS, onAltScreen, Reseeder, sameScreen } from './reseed.ts';
import { QueryStripper } from './strip.ts';
import { ImageStore } from './imagestore.ts';

/** The tmux session name every runner-launched terminal uses. */
export const TMUX_SESSION_NAME = 'kb';

export const HARNESSES = ['claude', 'codex', 'opencode', 'grok', 'omp', 'run'] as const;

/** Injected at compile time by `bun build --compile --define
 * KB_TAP_VERSION='"<version>"'` (release: the tag without its `v`; main
 * builds: `main-<sha12>`). Absent under `bun test` and an unstamped build. */
declare const KB_TAP_VERSION: string | undefined;

/** The version a tap reports for a raw stamp: whitespace dropped, one leading
 * `v` stripped when a digit follows, and an empty or missing stamp is the dev
 * marker (never a bare `0.0.0` that reads like a release). Mirrors
 * kb_term::version::normalize_stamp_version in Rust. */
export function stampedTapVersion(raw: string | undefined): string {
  const t = (raw ?? '').trim();
  const v = /^v[0-9]/.test(t) ? t.slice(1) : t;
  return v === '' ? UNSTAMPED_TAP_VERSION : v;
}

export const UNSTAMPED_TAP_VERSION = '0.0.0-dev';

/** What `--version` prints after `kb-tap `. package.json's "version" is not
 * the source (it stays 0.0.0 and is never hand-edited per release). */
export const TAP_VERSION = stampedTapVersion(
  typeof KB_TAP_VERSION === 'string' ? KB_TAP_VERSION : undefined,
);

/** The pinned xterm set the tap is built against (tap/package.json
 * `dependencies`). kb-term doctor's PINS expects exactly this set; the
 * viewer-side packages (@xterm/xterm, addon-image, addon-webgl) are the
 * SPA's and are not reported here. */
export const PINS: Record<string, string> = {
  '@xterm/headless': '6.0.0',
  '@xterm/addon-serialize': '0.14.0',
  '@xterm/addon-unicode-graphemes': '0.4.0',
  '@xterm/addon-unicode11': '0.9.0',
};

/** Full build pins as `--pins` prints them (doctor's parse_pins object map). */
export const PINS_JSON = JSON.stringify(PINS);

/** Session ids are spliced into a socket path; the runner mints 8..12
 * lowercase-alphanumeric ids (Rust `is_valid_term_id`). Reject anything
 * else before it can traverse out of s/<id>/ (audit F12). */
export const SESSION_RE = /^[a-z0-9]{8,12}$/;

export interface TapArgs {
  session?: string;
  runDir?: string;
  harness?: string;
  cols?: number;
  rows?: number;
  boundSid?: string;
  /** Accepted and checked, not used: the tap reports no colours of its own. */
  paneId?: string;
  socket?: string;
  sessionName?: string;
  storeDir?: string;
  version?: boolean;
  pins?: boolean;
}

export function parseArgs(argv: string[]): TapArgs {
  const out: TapArgs = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--version') out.version = true;
    else if (a === '--pins') out.pins = true;
    else if (a === '--session' && argv[i + 1] !== undefined) out.session = argv[++i];
    else if (a === '--run-dir' && argv[i + 1] !== undefined) out.runDir = argv[++i];
    else if (a === '--harness' && argv[i + 1] !== undefined) out.harness = argv[++i];
    else if (a === '--cols' && argv[i + 1] !== undefined) out.cols = Number(argv[++i]);
    else if (a === '--rows' && argv[i + 1] !== undefined) out.rows = Number(argv[++i]);
    else if (a === '--bound-sid' && argv[i + 1] !== undefined) out.boundSid = argv[++i];
    else if (a === '--pane-id' && argv[i + 1] !== undefined) out.paneId = argv[++i];
    else if (a === '--socket' && argv[i + 1] !== undefined) out.socket = argv[++i];
    else if (a === '--session-name' && argv[i + 1] !== undefined) out.sessionName = argv[++i];
    else if (a === '--store-dir' && argv[i + 1] !== undefined) out.storeDir = argv[++i];
  }
  return out;
}

function usage(): string {
  return `usage: kb-tap --session <id> --run-dir <dir> --harness <${HARNESSES.join('|')}> [--cols N --rows N --bound-sid SID --pane-id %N]`;
}

/** Grid must be xterm-sized and bounded (the runner supplies the pane's
 * real grid; anything else would desync twin/viewer cols). */
export interface TapStackOpts {
  session: string;
  runDir: string;
  harness: string;
  cols: number;
  rows: number;
  boundSid?: string;
  /** tmux server socket (default `<runDir>/s/<session>.sock`). */
  socket?: string;
  /** tmux session name to attach (default `kb`, the runner's name). */
  sessionName?: string;
  /** ImageStore dir (default `<runDir>/s/<session>/store`). */
  storeDir?: string;
  epoch: string;
  /** Test seam: inject the control spawn (fake tmux). */
  spawn?: SpawnFn;
  twin?: Twin;
  /** Test seam: join timing forwarded to TapServer. */
  quiesceMs?: number;
  joinWaitMs?: number;
  /** Test seam: the TapServer's clock (join deadline, stall bound). */
  now?: () => number;
  /** Test seam: pause between `syncGrid` retries (default 200 ms). */
  gridRetryMs?: number;
  /** Test seam: how long the exit frame waits (default EXIT_CHECK_MS). */
  exitCheckMs?: number;
  /** Test seam: called when the control client is lost while the session
   * lives on (default: exit with an error, so that the supervisor starts a
   * new tap; this one gets no more output). */
  onClientLost?: (reason: string) => void;
}

/** Longest the exit frame waits for the look at the dead pane, which can
 * itself wait for a twin still parsing a large output. What the look finds
 * later is for the viewers that join later. */
export const EXIT_CHECK_MS = 3000;

/** How many times `syncGrid` asks tmux for the window size before giving up. */
export const SYNC_GRID_ATTEMPTS = 5;

export interface TapStack {
  server: TapServer;
  control: Control;
  twin: Twin;
  reseeder: Reseeder;
  gfx: GraphicsExtractor;
  start(): Promise<void>;
  /** `start`, then `syncGrid` and `syncPane`, with joins held until the twin
   * shows what the pane shows: the whole start of the process. */
  boot(): Promise<void>;
  /** Take over a pane that is already in use (a restarted tap): reseed the
   * twin from tmux, history included, so a joining viewer gets the screen
   * and the pane's modes, and seed the withholder's alt flag, so that a
   * full-screen app's next mouse re-enable is not stripped as a main-screen
   * one. A blank pane (a new terminal) is left alone. Best effort; never
   * throws. */
  syncPane(): Promise<void>;
  /** Apply a grid change: twin resize + resize marker (audit F6). */
  setGrid(cols: number, rows: number): void;
  /** Ask tmux for the window's current size and apply it. A tap started
   * after a take-size (a restart) otherwise keeps the launch grid until the
   * next resize. Best effort: a null or failed reply is retried a bounded
   * number of times (SYNC_GRID_ATTEMPTS), then one stderr line names the
   * session; it never throws. */
  syncGrid(): Promise<void>;
  stop(): void;
}

/**
 * Build and wire the whole production chain without starting it, so tests
 * can drive control-mode lines in and viewer bytes out.
 */
export function createTapStack(opts: TapStackOpts): TapStack {
  const twin = opts.twin ?? makeTwin(opts.cols, opts.rows);
  const store = new ImageStore({
    sessionDir: opts.storeDir ?? pathJoin(opts.runDir, 's', opts.session, 'store'),
  });
  const gfx = new GraphicsExtractor(store);
  const strips = new Map<string, QueryStripper>();
  const stripPending = (): number => {
    let n = 0;
    for (const s of strips.values()) n += s.pending();
    return n;
  };

  const server = new TapServer({
    runDir: opts.runDir,
    session: opts.session,
    harness: opts.harness,
    boundSid: opts.boundSid,
    epoch: opts.epoch,
    cols: opts.cols,
    rows: opts.rows,
    twin,
    stripPending,
    quiesceMs: opts.quiesceMs,
    joinWaitMs: opts.joinWaitMs,
    now: opts.now,
  });

  const control = new Control({
    tmuxBin: process.env.KB_TMUX_BIN ?? 'tmux',
    socketPath: opts.socket ?? pathJoin(opts.runDir, 's', `${opts.session}.sock`),
    // The runner's tmux server (one per terminal, socket s/<id>.sock)
    // always names its single session `kb` (runner launch's
    // `new-session -s kb`), and the runner starts the tap with only
    // --session/--run-dir, so `kb` is the attach target by default.
    sessionName: opts.sessionName ?? TMUX_SESSION_NAME,
    spawn: opts.spawn,
  });
  const reseeder = new Reseeder(control, server.reseedTwin(), { feedQueued: false });
  // feedQueued false: the Reseeder's post-B queue exists only for the
  // quiescence/A/B bookkeeping. The TapServer chain is the single twin
  // feeder and feeds those bytes post-withhold after the pause ends, so
  // the Reseeder must not feed the queued raw bytes too (that would
  // double-feed the twin and reintroduce withheld bytes).

  const feedStrip = (pane: string, raw: Uint8Array): void => {
    let s = strips.get(pane);
    if (!s) {
      s = new QueryStripper();
      strips.set(pane, s);
    }
    const stripped = s.push(raw);
    if (stripped.length === 0) return;
    server.feed(gfx.push(stripped));
  };

  // Control already decoded %output lines (octal unescape + dedupe the raw
  // control stream); the pane's bytes go through that pane's stripper only.
  let outputs = 0; // `%output` lines so far; the tap's own bytes do not count
  control.onOutput((pane, bytes) => {
    outputs++;
    // Stamped here, ahead of every stage: the stripper may hold the whole
    // chunk and the graphics stage swallows image chunks, and a producer
    // that is busy writing those must not look silent to the stall bound.
    if (bytes.length > 0) server.noteProducerOutput();
    feedStrip(pane, bytes);
  });

  // Serialized: a pause or an end during a slow reseed queues behind it
  // instead of overwriting Reseeder.active or racing twin.reset().
  let reseedChain: Promise<void> = Promise.resolve();
  const reseed = (pane: string): Promise<void> => {
    if (!PANE_ID_RE.test(pane)) return Promise.resolve();
    reseedChain = reseedChain.then(async () => {
      let head = 0;
      let capturedTo = 0;
      // Single twin-write owner: pause the TapServer's feed chain, drain
      // the pre-pause items before the reseed's twin.reset(), and feed
      // the capture through the ground-tracking reseedTwin facade.
      server.setTwinPaused(true);
      try {
        await server.drainTwinQueue();
        await reseeder.reseed(pane, {
          onCaptured: () => {
            head = server.head;
          },
        });
        capturedTo = head;
      } catch (err: unknown) {
        console.error(`kb-tap: reseed failed: ${err instanceof Error ? err.message : String(err)}`);
      } finally {
        server.setTwinPaused(false, capturedTo);
      }
    });
    return reseedChain;
  };
  control.onPause((pane) => void reseed(pane));
  // The runner's take-size is a tmux `resize-window`; tmux announces it with
  // `%layout-change`, in order with the pane's %output. The twin, the
  // profile and every live viewer follow it here.
  // Each layout bumps a generation: a syncGrid query that was in flight
  // when it landed holds an OLDER answer and must not overwrite it.
  let layoutGen = 0;
  control.onLayout((grid) => {
    layoutGen++;
    server.setGrid(grid.cols, grid.rows);
  });
  const onClientLost = opts.onClientLost ?? ((reason: string): void => {
    console.error(`kb-tap ${opts.session}: lost the control client (${reason}); exiting for a restart`);
    process.exit(1);
  });
  // How often the program was started again: tells whether the end a delayed
  // step belongs to is still the current one.
  let respawns = 0;
  // Give the stream the output tmux dropped when `pane` closed, if any. The
  // first look takes only the lines the comparison reads; a loss that
  // scrolled further takes a second one.
  const catchUp = async (pane: string): Promise<void> => {
    const run = respawns;
    const seen = outputs;
    const kept = makeTwin(twin.cols, twin.rows);
    try {
      for (let history = COMPARED_SCREENS * kept.rows; ; ) {
        const { historySize } = await reseeder.reseed(pane, { twin: kept, history });
        await server.drainTwinQueue();
        // A new program runs, or its output is here already: the old screen is
        // history.
        if (respawns !== run || outputs !== seen) return;
        // The same text can still end inside a sequence or a frame, and then
        // no receiver would read what a next program prints.
        if (sameScreen(twin, kept) && !server.cutShort) return;
        const scrolled = Math.min(CATCH_UP_LINES, Math.max(0, historySize - (twin.lineCount('normal') - twin.rows)));
        if (scrolled <= history) {
          strips.delete(pane); // may hold the start of a sequence that was lost
          server.catchUp(catchUpBytes(kept, scrolled), onAltScreen(kept));
          return;
        }
        history = scrolled;
      }
    } catch (err) {
      console.error(`kb-tap ${opts.session}: could not read the dead pane: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      kept.dispose();
    }
  };
  // One exit frame per end: a report can repeat, and a dead session is
  // removed later with a `%exit` of its own. A pane that lives again (a
  // respawn) arms the next one. If it does so before this end was told, the
  // end is never told: the frame would close a running terminal.
  let ended = false;
  const end = (code: number | null, pane: string | null): void => {
    if (ended) return;
    ended = true;
    const run = respawns;
    let told = false;
    const tell = (): void => {
      if (told || respawns !== run) return;
      told = true;
      server.recordExit(code);
    };
    const timer = setTimeout(tell, opts.exitCheckMs ?? EXIT_CHECK_MS);
    // Behind a reseed still running: both use the one Reseeder.
    reseedChain = reseedChain.then(async () => {
      if (pane !== null && respawns === run) await catchUp(pane);
      clearTimeout(timer);
      tell();
    });
  };
  control.onProgram((state) => {
    if (state.dead) {
      end(state.code, state.pane);
    } else if (ended) {
      ended = false;
      respawns++;
      server.recordRespawn();
    }
  });
  control.onExit((reason) => {
    if (exitEndsSession(reason)) end(null, null);
    else onClientLost(reason);
  });

  return {
    server,
    control,
    twin,
    reseeder,
    gfx,
    setGrid(cols: number, rows: number): void {
      server.setGrid(cols, rows);
    },
    async syncGrid(): Promise<void> {
      const waitMs = opts.gridRetryMs ?? 200;
      for (let attempt = 0; attempt < SYNC_GRID_ATTEMPTS; attempt++) {
        if (attempt > 0 && waitMs > 0) await new Promise<void>((r) => setTimeout(r, waitMs));
        try {
          const gen = layoutGen;
          const grid = await control.queryGrid();
          // A %layout-change handled while the query was in flight is newer
          // than this reply: drop the reply, the layout already set the grid.
          if (gen !== layoutGen) return;
          if (grid !== null) {
            server.setGrid(grid.cols, grid.rows);
            return;
          }
        } catch {
          // Retry: the layout notifications still follow either way.
        }
      }
      console.error(`kb-tap ${opts.session}: could not read the window size after ${SYNC_GRID_ATTEMPTS} attempts; keeping ${opts.cols}x${opts.rows} until a layout change`);
    },
    async syncPane(): Promise<void> {
      try {
        const state = await control.queryPaneState();
        if (state === null || state.blank) return;
        // The stream only ever tells the withholder about alt TRANSITIONS it
        // sees: after a restart on an alt pane that is none. tmux knows.
        if (state.alt) server.withholder.setAlt(true);
        await reseed(state.pane);
      } catch (err) {
        console.error(`kb-tap ${opts.session}: could not read the pane's state: ${err instanceof Error ? err.message : String(err)}`);
      }
    },
    async boot(): Promise<void> {
      server.holdJoins(true);
      try {
        await this.start();
        await this.syncGrid();
        await this.syncPane();
      } finally {
        server.holdJoins(false);
      }
    },
    async start(): Promise<void> {
      await server.listen();
      try {
        await control.start();
      } catch (err) {
        await server.close();
        throw err;
      }
    },
    stop(): void {
      for (const [pane, s] of strips) {
        const tail = s.flush();
        if (tail.length > 0) feedStrip(pane, tail);
      }
      control.stop();
      void server.close();
    },
  };
}

const args = parseArgs(process.argv.slice(2));

if (args.version === true) {
  console.log(`kb-tap ${TAP_VERSION}`);
} else if (args.pins === true) {
  console.log(PINS_JSON);
} else if (args.harness !== undefined && !(HARNESSES as readonly string[]).includes(args.harness)) {
  // Reject an unknown harness up front: it would otherwise be emitted in
  // hello frames that both decoders refuse (a closed set in Rust and wire.ts).
  console.error(usage());
  process.exit(2);
} else if (args.session === undefined) {
  console.log('kb-tap placeholder');
} else if (!SESSION_RE.test(args.session)) {
  console.error(usage());
  process.exit(2);
} else if ((args.cols !== undefined && !(Number.isInteger(args.cols) && args.cols >= 1 && args.cols <= 1000)) ||
           (args.rows !== undefined && !(Number.isInteger(args.rows) && args.rows >= 1 && args.rows <= 1000))) {
  console.error(usage());
  process.exit(2);
} else if (args.paneId !== undefined && !PANE_ID_RE.test(args.paneId)) {
  console.error(usage());
  process.exit(2);
} else {
  const stack = createTapStack({
    session: args.session,
    runDir: args.runDir ?? process.env.KB_TERM_RUN_DIR ?? '/run/kb-term',
    harness: args.harness ?? 'omp',
    cols: args.cols ?? 120,
    rows: args.rows ?? 40,
    boundSid: args.boundSid,
    socket: args.socket,
    sessionName: args.sessionName,
    storeDir: args.storeDir,
    epoch: randomUUID().replaceAll('-', ''),
  });
  await stack.boot();
  const shutdown = () => {
    stack.stop();
    process.exit(0);
  };
  process.on('SIGTERM', shutdown);
  process.on('SIGINT', shutdown);
}
