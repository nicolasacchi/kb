// kb-term tap: the multi-viewer service. Numbers the post-transform stream
// into the ring, fans out to viewers over one unix-socket connection
// (tap.sock), and joins late viewers atomically: hello, profile, imagedefs,
// seed, then live bytes from exactly the offset the seed corresponds to.
//
// Quiescence (brief rule 4, T6 gate): a join waits until the twin has parsed
// through ring.head AND synchronized output is OFF AND the ground tracker is
// at ground AND no query-strip bytes are held; preferred additionally no
// output for KB_TAP_QUIESCE_MS (default 50). The silence is only a
// preference: a pane that never pauses is joined after NOISY_JOIN_WAIT_MS as
// soon as everything else holds, and counts stats.degradedJoins. If the rest
// does not hold by KB_TAP_JOIN_WAIT_MS (default 3000), or the seed cannot be
// built, the viewer gets error{busy} and is closed. A join never falls
// inside a synchronized frame. A stream that stops inside a sequence or a
// character (its program is paused, or tmux dropped the rest) may never get
// back to ground: after SYNC_STALL_MS without a producer byte the join goes
// ahead, and its seed ends with the unfinished bytes, so that the viewer's
// parser waits for the rest exactly as the twin's does.
//
// Seed pump: a seed can be megabytes, so it is sent like live bytes, in
// LIVE_CHUNK steps that stop while the transport is blocked. It goes ahead of
// markers and live bytes, which wait in the ring until it is out.
//
// Park: a viewer nobody looks at keeps its socket but gets no output
// (`park`). `unpark` replays what it missed when that is little, and
// otherwise sends the current screen with a short history. See `park` and
// `unpark` below for every transition.
//
// Stall bound: a synchronized frame whose producer has sent nothing for
// SYNC_STALL_MS is ended by the tap (`CSI ? 2026 l` enters the stream as
// ordinary numbered bytes), so sync counts as ON for the gate only while the
// frame is still being fed. "Sent" means reached the tap: bytes an earlier
// stage holds or swallows (a query being judged, the chunks of an image)
// count, so a frame that keeps receiving bytes is never stalled, however
// long it lasts and whether or not anything reaches the stream. A frame
// stalled inside a sequence or a character ends too: CAN drops what was sent
// of it, and the same bytes follow the frame end again.

import { randomUUID } from 'node:crypto';
import { mkdirSync, unlinkSync, chmodSync } from 'node:fs';
import { connect, createServer, type Server, type Socket } from 'node:net';
import { join as pathJoin } from 'node:path';
import { buildMediaStub, type GfxItem, type ImageDef } from './graphics.ts';
import { GroundTracker } from './ground.ts';
import { Withholder } from './withhold.ts';
import { Ring } from './ring.ts';
import { buildSeed } from './seed.ts';
import type { Twin } from './twin.ts';
import {
  ENV_BINARY,
  ENV_CONTROL,
  ENV_TEXT,
  decodeTextFrame,
  encodeBinaryFrame,
  encodeEnvelope,
  encodeServerFrame,
  encodeStatsResponse,
  EnvelopeDecoder,
  FrameError,
  parseS2C,
  wrapS2C,
  type ControlMessage,
  type Envelope,
  type ServerFrame,
  type StatsResponse,
} from './wire.ts';

const LIVE_CHUNK = 64 * 1024;
const LAG_LIMIT = 8 * 1024 * 1024;
/** Lag allowed while a seed is still being sent and until the viewer has
 * caught up after it: a slow link needs that time, and dropping the viewer at
 * LAG_LIMIT would only make it start the same seed again. Three quarters of
 * the default ring, so the bytes it still needs stay readable. */
const SEED_LAG_LIMIT = 24 * 1024 * 1024;
/** How much an unparked viewer is sent as a plain replay; more than this and
 * the current screen is cheaper. A full-screen program redraws the same cells
 * over and over, so on the alternate screen that point comes much earlier. */
const UNPARK_REPLAY_LIMIT = 1024 * 1024;
const UNPARK_REPLAY_LIMIT_ALT = 256 * 1024;
/** History lines in the screen an unparked viewer gets. */
const REFRESH_SCROLLBACK = 2000;
/** Most bytes one queued twin feed collects (see queueForTwin). */
const TWIN_ITEM_MAX = 256 * 1024;
/** How long a join holds out for silence before it accepts a noisy pane. */
const NOISY_JOIN_WAIT_MS = 250;
/** Longest unfinished sequence the tap sends again (see unfinishedTail). */
const UNFINISHED_MAX = 64 * 1024;
const CAN = 0x18;
const ESC = 0x1b;
const CLIPBOARD_WINDOW_MS = 10_000;
const DEFAULT_QUISCE_MS = 50;
export const DEFAULT_JOIN_WAIT_MS = 3000;
/** How long a synchronized frame (`CSI ? 2026 h`) may sit with no producer
 * byte reaching the tap before the tap ends it. A producer that opens a
 * frame and then stalls or dies would otherwise freeze every live viewer on
 * its last painted frame and keep the join gate closed for good; terminals bound a
 * synchronized update with a timeout of about this size for the same
 * reason. It is a third of DEFAULT_JOIN_WAIT_MS on purpose: a join that
 * starts at any point of a stalled frame sees the frame end, and the twin
 * parse it, well inside its first wait instead of answering busy. */
export const SYNC_STALL_MS = 1000;

/** Runs `cb` once after `ms`; the returned function cancels it. */
export type Scheduler = (cb: () => void, ms: number) => () => void;

const timeoutScheduler: Scheduler = (cb, ms) => {
  const timer = setTimeout(cb, ms);
  // A pending check is never the reason the process stays alive.
  timer.unref();
  return () => clearTimeout(timer);
};

/** The session id is spliced into the tap.sock path; only the runner's
 * own id form is safe. Validated at the class boundary (main.ts does the
 * same check for its CLI args); any other caller gets a throw, never a
 * path traversal. */
const SESSION_RE = /^[a-z0-9]{8,12}$/;

export type Profile = 'desktop' | 'phone';

/** History lines a full join carries: the seed holds as many as the profile
 * frame announces. */
const PROFILE_SCROLLBACK: Record<Profile, number> = { desktop: 50000, phone: 20000 };

/** Produces the seed bytes for a late joiner at the twin's current offset.
 * The production default builds T6's state-restore seed (serialize body +
 * tail) via `buildSeed`; tests inject a recording stub. */
export type SeedMaker = (twin: Twin, scrollback: number, atOffset: number) => Uint8Array;

export interface Transport {
  /** Hand the bytes to the transport/socket buffer and report backpressure.
   * Node semantics (and the mock transport models exactly this): `write()`
   * ALWAYS hands the bytes off -- a `false` return only means "stop writing
   * until 'drain'", never "the bytes were rejected". Callers must commit the
   * handoff before honouring the pause signal (see `serviceViewer`), or a
   * drained re-service would write the same range twice. */
  write(bytes: Uint8Array): boolean;
  close(): void;
  onDrain(cb: () => void): void;
  onClose(cb: () => void): void;
}

export interface TapServerOpts {
  session: string;
  harness: string;
  boundSid?: string;
  epoch?: string;
  runDir?: string;
  cols?: number;
  rows?: number;
  twin?: Twin | null;
  makeSeed?: SeedMaker;
  testMode?: boolean;
  rewind?: number;
  now?: () => number;
  /** Test seam: how the stall check of an open synchronized frame is
   * scheduled (default: an unref'd setTimeout). The decision itself always
   * reads `now`. */
  schedule?: Scheduler;
  quiesceMs?: number;
  joinWaitMs?: number;
  /** Held query-strip bytes (main wires the per-pane pipeline's pending here);
   * a join never counts as quiescent while these are undecided. */
  stripPending?: () => number;
  /** Test only: shrink the ring so >cap chunk handling is reachable. */
  ringCap?: number;
  /** Where the tap's own diagnostic lines go (the busy decision's state, a
   * twin latch's cause, a stalled synchronized frame's end). Default: stderr
   * (the supervisor's tap.err in CI). */
  debugSink?: (line: string) => void;
}

interface PendingControl {
  offset: number;
  frame: string;
  /** The marker's seq; null for a clipboard frame, which has none. */
  seq: number | null;
}

/** Bytes queued for the twin that it has not started on yet. */
interface TwinItem {
  parts: Uint8Array[];
  size: number;
  /** Stream offset after the last byte. */
  end: number;
  duringPause: boolean;
  gate: Promise<void> | null;
  tapOwn: boolean;
}

/** `full`: hello, profile and the history the viewer asked for. `refresh`:
 * the current screen for a viewer that already has a hello (unpark). */
type JoinKind = 'full' | 'refresh';

/** One waiting join. Compared by identity: a viewer whose `join` is another
 * object (or null) has moved on, and the old wait ends without a frame. */
interface JoinRequest {
  kind: JoinKind;
}

/** A seed on its way to one viewer. */
interface SeedJob {
  bytes: Uint8Array;
  offset: number;
  pos: number;
}

interface Viewer {
  id: string;
  profile: Profile;
  /** Most history lines a full join sends it; null = all its profile holds. */
  history: number | null;
  connection: Connection;
  sentOffset: number;
  lastTypedAt: number;
  pending: PendingControl[];
  /** Total bytes of queued control frames (clipboards, markers): bounded
   * by LAG_LIMIT like socket bytes, so a blocked viewer cannot grow
   * memory without bound. */
  pendingBytes: number;
  state: 'joining' | 'live' | 'parked';
  /** The join being waited for; null unless `joining`. */
  join: JoinRequest | null;
  /** The part of a seed not handed to the transport yet. */
  seed: SeedJob | null;
  /** SEED_LAG_LIMIT applies: a seed was started and the viewer has not been
   * within LAG_LIMIT of the head since it went out. */
  catchingUp: boolean;
  /** Newest marker seq the viewer has: handed to its transport, covered by
   * its seed, or named by its own resume. */
  sentMseq: number;
  /** A hello went out, so other text frames may follow. */
  greeted: boolean;
  /** The viewer has no complete screen (parked before or during its seed), so
   * a replay from `sentOffset` would be painted on nothing. */
  screenLost: boolean;
  /** Seq of an `exit` marker this viewer must still get: it was connected when
   * the program ended, or resumed from before that. Null once sent, and for a
   * viewer that joined a terminal already dead: it gets the dead screen, not a
   * second report of the same end. */
  owedExit: number | null;
}

/** One attached transport; callers only hand it back to `feedTransport`. */
export interface Connection {
  transport: Transport;
  viewers: Set<string>;
  decoder: EnvelopeDecoder;
  pendingBacklog: number;
  blocked: boolean;
  closed: boolean;
}

class NetTransport implements Transport {
  constructor(private socket: Socket) {}
  write(bytes: Uint8Array): boolean {
    return this.socket.write(bytes);
  }
  close(): void {
    // end (not destroy): a busy frame written immediately before close must
    // reach the client before the FIN.
    this.socket.end();
  }
  onDrain(cb: () => void): void {
    this.socket.on('drain', cb);
  }
  onClose(cb: () => void): void {
    this.socket.on('close', cb);
  }
}

function sleep(ms: number): Promise<void> {
  const { promise, resolve } = Promise.withResolvers<void>();
  setTimeout(resolve, ms);
  return promise;
}

function envNumber(name: string, fallback: number): number {
  const raw = process.env[name];
  if (raw === undefined || raw === '') return fallback;
  const n = Number(raw);
  return Number.isFinite(n) && n >= 0 ? n : fallback;
}

function joinParts(parts: Uint8Array[], size: number): Uint8Array {
  if (parts.length === 1) return parts[0];
  const out = new Uint8Array(size);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/** Resume coordinates must be safe integers >= 0 ("bad-frame" otherwise). */
function validOffset(value: unknown, name: string): number {
  if (!Number.isSafeInteger(value) || (value as number) < 0) {
    throw new FrameError(`bad-frame: resumefrom.${name} must be a safe integer >= 0`);
  }
  return value as number;
}

/** The one epoch grammar (kb-server `parse_resume`, kb-term `is_valid_epoch`
 * and this check share the golden table tests/fixtures/epoch-grammar.json):
 * 1..=64 of [A-Za-z0-9_-]. The tap mints 32 hex characters. The tap also
 * accepts the empty string: the runner writes `epoch: ""` for a bare resume
 * (`?from=` without an epoch), which never equals the tap's own epoch and so
 * downgrades to a full join. Clients cannot send it (kb-server and kb-term
 * refuse an empty epoch). */
const EPOCH_RE = /^[A-Za-z0-9_-]{0,64}$/;

function validEpoch(value: unknown): string {
  if (typeof value !== 'string') throw new FrameError('bad-frame: resumefrom.epoch must be a string');
  if (!EPOCH_RE.test(value)) throw new FrameError('bad-frame: resumefrom.epoch is not a valid epoch');
  return value;
}

/** A viewer id that wrapS2C can carry: a 1..255-byte string. */
function validViewerId(value: unknown, t: string): string {
  if (typeof value !== 'string' || value.length === 0 || Buffer.byteLength(value, 'utf-8') > 255) {
    throw new FrameError(`bad-frame: ${t}.viewer must be a 1..255-byte string`);
  }
  return value;
}

export class TapServer {
  readonly ring: Ring;
  readonly withholder = new Withholder({ resetMouseOnAltExit: true });
  epoch: string;
  readonly sockPath: string;
  stats = { joins: 0, degradedJoins: 0 };

  private readonly session: string;
  private readonly harness: string;
  private readonly boundSid: string | null;
  private cols: number;
  private rows: number;
  private readonly twin: Twin | null;
  private readonly makeSeed: SeedMaker;
  private readonly testMode: boolean;
  private readonly rewind: number;
  private readonly now: () => number;
  private readonly schedule: Scheduler;
  private readonly quiesceMs: number;
  private readonly joinWaitMs: number;
  private readonly getStripPending: () => number;
  private readonly debugSink: (line: string) => void;

  private readonly viewers = new Map<string, Viewer>();
  private readonly connections = new Set<Connection>();
  private readonly defsByKey = new Map<string, ImageDef>();
  private readonly pendingJoins = new Set<Promise<unknown>>();
  private readonly ground = new GroundTracker();
  private twinOffset = 0;
  /** Queued twin resizes not yet applied (see setGrid). */
  private twinResizePending = 0;
  private twinTail: Promise<void> = Promise.resolve();
  /** The last queued twin feed while it can still take more bytes: it has not
   * started and nothing else is queued behind it. */
  private openTwinItem: TwinItem | null = null;
  /** Seq of the `exit` marker while the program is dead (recordExit,
   * recordRespawn). */
  private exitSeq: number | null = null;
  /** When producer bytes last came out of the transform stages (the tap's
   * own frame end, see endStalledSyncFrame, does not count). */
  private lastFeedAt = 0;
  /** When the producer last sent anything at all, including bytes an
   * earlier stage held or swallowed (noteProducerOutput). The stall bound
   * measures this one: `lastFeedAt` stands still while an image streams. */
  private lastProducerAt = 0;
  /** Cancels the scheduled stall check of an open synchronized frame
   * (armSyncStallTimer); null when none is scheduled. */
  private cancelSyncStallCheck: (() => void) | null = null;
  /** unfinishedTail's answer, and the head it was read at (-1: never). */
  private tail: Uint8Array = new Uint8Array(0);
  private tailHead = -1;
  private server: Server | null = null;
  /** Latched after any twin feed failure: joins then take the busy path
   * rather than lose the (twinOffset, head] gap. */
  private twinBroken = false;
  /** Reseed pause gate (see setTwinPaused): items enqueued while paused
   * wait on this gate; items enqueued before the pause skip their twin
   * leg if they execute while paused (the reseed capture re-supplies
   * those bytes). */
  private twinGate: Promise<void> | null = null;
  private resumeGate: (() => void) | null = null;
  private twinPaused = false;
  /** Stream offset the last reseed capture covers: bytes queued up to here
   * while the twin was paused are in the capture already. */
  private capturedTo = 0;
  /** See holdJoins. */
  private joinsHeld = false;
  /** Chain items enqueued but not yet settled (in-flight twin feeds). */
  private twinInflight = 0;
  /** A twin leg was skipped by a pause: its bytes are covered by the
   * reseed capture, so twinOffset must resync to head once the chain has
   * fully drained after the resume. */
  private needsOffsetResync = false;

  constructor(opts: TapServerOpts) {
    if (!SESSION_RE.test(opts.session)) {
      throw new Error(`invalid session id for tap.sock path: ${JSON.stringify(opts.session)}`);
    }
    this.session = opts.session;
    this.harness = opts.harness;
    this.boundSid = opts.boundSid ?? null;
    this.epoch = opts.epoch ?? randomUUID().replaceAll('-', '');
    const runDir = opts.runDir ?? process.env.KB_TERM_RUN_DIR ?? '/run/kb-term';
    this.sockPath = pathJoin(runDir, 's', this.session, 'tap.sock');
    this.cols = opts.cols ?? 120;
    this.rows = opts.rows ?? 40;
    this.twin = opts.twin ?? null;
    // T6's state-restore seed is the production default; tests inject a stub
    // maker (buildSeed requires a real twin's xterm internals, stub twins
    // cannot serve it).
    this.makeSeed = opts.makeSeed ?? ((twin, scrollback, atOffset) => {
      const seed = buildSeed(twin, {
        scrollback,
        atOffset,
        // joinNow appends the sequence the stream ends inside, if any: the
        // twin's screen itself holds nothing of it.
        ground: new GroundTracker(),
        // joinNow's `twinOffset === X && !twinBroken` guard is the
        // twin-behind check for this caller, so nothing is in flight here.
        pending: 0,
      });
      return seed.bytes;
    });
    this.testMode = opts.testMode ?? process.env.KB_TAP_TEST === '1';
    this.rewind = opts.rewind ?? 0;
    // Monotonic clock: only elapsed time is ever measured (join deadline,
    // clipboard window); a wall-clock backward step must not extend a
    // deadline the way Date.now would.
    this.now = opts.now ?? (() => performance.now());
    this.schedule = opts.schedule ?? timeoutScheduler;
    this.quiesceMs = opts.quiesceMs ?? envNumber('KB_TAP_QUIESCE_MS', DEFAULT_QUISCE_MS);
    this.joinWaitMs = opts.joinWaitMs ?? envNumber('KB_TAP_JOIN_WAIT_MS', DEFAULT_JOIN_WAIT_MS);
    this.getStripPending = opts.stripPending ?? (() => 0);
    this.debugSink = opts.debugSink ?? ((line) => console.error(line));
    this.lastFeedAt = this.now();
    this.lastProducerAt = this.lastFeedAt;
    this.ring = new Ring(opts.ringCap);
  }

  get head(): number {
    return this.ring.head;
  }
  get viewerCount(): number {
    return this.viewers.size;
  }

  /** In-flight `requestJoin` count (test seam: lets a test wait until a join
   * has started and until it has settled, instead of guessing with sleeps). */
  get pendingJoinCount(): number {
    return this.pendingJoins.size;
  }

  /** The producer just sent bytes. The caller that reads the producer calls
   * this for every chunk BEFORE the transform stages run, because those may
   * hold or swallow the whole chunk (a query still being judged, a
   * non-final image chunk) and then nothing reaches `feed`. */
  noteProducerOutput(): void {
    this.lastProducerAt = this.now();
  }

  /** Feed one post-transform item batch (T4 graphics stage output). */
  feed(items: GfxItem[]): void {
    // Anything the stages let through is producer output too, whoever the
    // caller is (a finished image arrives as a marker, with no bytes).
    if (items.length > 0) this.noteProducerOutput();
    for (const item of items) {
      if (item.kind === 'bytes') {
        this.feedBytes(item.data);
      } else if (item.kind === 'imagedef') {
        const def = item.def;
        // Keep only the latest generation per id: superseded gens are not
        // twin-buffer state and must not accumulate within the epoch.
        for (const [key, prev] of this.defsByKey) {
          if (prev.id === def.id && prev.gen !== def.gen) this.defsByKey.delete(key);
        }
        this.defsByKey.set(`${def.id}:${def.gen}`, def);
        this.recordMarker((seq, offset) =>
          encodeServerFrame({ t: 'imagedef', seq, id: def.id, gen: def.gen, sha256: def.sha256, mime: def.mime, w: def.w, h: def.h, cols: def.cols, rows: def.rows, offset }),
        );
      } else if (item.kind === 'gfxreset') {
        const gen = item.gen;
        this.recordMarker((seq, offset) => encodeServerFrame({ t: 'gfxreset', seq, gen, offset }));
      } else {
        // mediadef: stub bytes only (the mediadef itself is its marker).
        this.feedBytes(buildMediaStub(item.mediaKind, item.sha256, item.len));
      }
    }
  }

  /**
   * Record an in-order control marker: assigns the seq via the ring, stores
   * the frame, and queues it for every live viewer at its offset.
   */
  recordMarker(build: (seq: number, offset: number) => string): number {
    const seq = this.ring.addMarker(build);
    for (const viewer of this.viewers.values()) {
      if (viewer.state !== 'live') continue;
      const frame = build(seq, this.ring.head);
      viewer.pending.push({ offset: this.ring.head, frame, seq });
      viewer.pendingBytes += frame.length;
    }
    return seq;
  }

  /**
   * The program ended: record the `exit` marker and deliver it now. No byte
   * follows it, so a marker that only waited for the next byte would never
   * go out. Parked viewers are unparked first and get what they missed, then
   * the exit. A seed does not show that the program ended, so a viewer still
   * waiting for one gets the exit after it (joinNow). A viewer that joins
   * later gets no exit. `code` is null when tmux knows no exit status.
   */
  recordExit(code: number | null): void {
    for (const viewer of [...this.viewers.values()]) this.unpark(viewer);
    const exitSeq = this.recordMarker((seq, offset) => encodeServerFrame({ t: 'exit', seq, code, offset }));
    this.exitSeq = exitSeq;
    for (const viewer of [...this.viewers.values()]) {
      viewer.owedExit = exitSeq;
      this.serviceViewer(viewer);
    }
  }

  /** A program runs in the terminal again after it ended. A viewer still
   * waiting for its screen will see the running program: the old exit after
   * that screen would tell it that a live terminal is over. For the same
   * reason no later resume replays that exit. An exit already queued for a
   * viewer keeps its place, ahead of the new program's bytes. */
  recordRespawn(): void {
    if (this.exitSeq !== null) this.ring.dropMarker(this.exitSeq);
    this.exitSeq = null;
    for (const viewer of this.viewers.values()) {
      if (viewer.state === 'joining') viewer.owedExit = null;
    }
  }

  private feedBytes(data: Uint8Array): void {
    if (data.length === 0) return;
    const { bytes, clipboards } = this.withholder.push(data, this.ring.head);
    this.pushStream(bytes);
    this.lastFeedAt = this.now();
    this.armSyncStallTimer();
    for (const ev of clipboards) {
      for (const viewer of this.viewers.values()) {
        if (viewer.state !== 'live') continue;
        if (this.now() - viewer.lastTypedAt > CLIPBOARD_WINDOW_MS) continue;
        const frame = encodeServerFrame({ t: 'clipboard', offset: ev.offset, data_b64: ev.data_b64 });
        viewer.pending.push({ offset: ev.offset, frame, seq: null });
        viewer.pendingBytes += frame.length;
      }
    }
    for (const conn of this.connections) this.serviceConnection(conn);
  }

  /** Number post-withhold bytes into the ring and queue them for the twin,
   * in order. The one way bytes enter the shared stream: producer output
   * and the tap's own frame end (endStalledSyncFrame) both take it, so
   * ring.head, twinOffset and every viewer's sentOffset count the same
   * bytes. `tapOwn` marks bytes the tap made up itself, which a reseed
   * capture can never contain. */
  private pushStream(bytes: Uint8Array, tapOwn = false): void {
    if (bytes.length === 0) return;
    this.ring.push(bytes);
    if (this.twin !== null) {
      // Feed the transformed bytes themselves, not a ring re-read: a
      // chunk larger than the ring cap retains only its tail in the
      // ring, but the twin must parse the whole stream.
      this.queueForTwin(this.twin, bytes, this.ring.head, tapOwn);
    } else {
      this.twinOffset = this.ring.head;
      this.ground.push(bytes);
    }
  }

  /**
   * Queue bytes for the twin, in order. The twin finishes one feed per timer
   * tick, and tmux sends many small records, so records that wait are
   * collected into one feed of at most TWIN_ITEM_MAX. Only the last item may
   * grow, and only while it has not started and the new bytes would be
   * treated exactly like the ones it holds: a pause, bytes of the tap's own
   * and a grid change (setGrid) each start a new item. How far a reseed's
   * capture reaches is known only at the resume, so an item of a pause can
   * hold bytes from both sides of that point: only the part after it is fed.
   */
  private queueForTwin(twin: Twin, bytes: Uint8Array, end: number, tapOwn: boolean): void {
    const duringPause = this.twinPaused;
    const gate = duringPause ? this.twinGate : null;
    const last = this.openTwinItem;
    if (last !== null && last.duringPause === duringPause && last.gate === gate && last.tapOwn === tapOwn && last.size + bytes.length <= TWIN_ITEM_MAX) {
      last.parts.push(bytes);
      last.size += bytes.length;
      last.end = end;
      return;
    }
    const item: TwinItem = { parts: [bytes], size: bytes.length, end, duringPause, gate, tapOwn };
    this.openTwinItem = item;
    this.twinInflight++;
    this.twinTail = this.twinTail
      .then(() => gate ?? Promise.resolve())
      .then(async () => {
        // Started: later bytes go into an item of their own.
        if (this.openTwinItem === item) this.openTwinItem = null;
        // Pre-pause items that execute after the pause started are
        // skipped: their bytes were emitted before the reseed's
        // capture, so the capture (twin.reset() + capture feeds)
        // already reflects them; re-feeding them after the reset
        // would replay them onto the fresh twin. During-pause items
        // pass through the gate and feed once resumed.
        const overtaken = !duringPause && this.twinPaused;
        if (overtaken) {
          this.needsOffsetResync = true;
          // The tap's own frame end is in no capture: tmux never saw it.
          // It runs before the reseed touches the twin (the reseed
          // drains this queue first), so feeding it is harmless if the
          // twin is then reset, and if the reseed gives up without a
          // reset it is the only thing that takes the twin out of the
          // mode the withholder already calls off.
          if (!tapOwn) return;
        }
        // An item's bytes are contiguous in the stream (only the newest one
        // grows), so its start follows from its end.
        const covered = duringPause ? Math.max(0, this.capturedTo - (item.end - item.size)) : 0;
        if (covered >= item.size) {
          if (item.end > this.twinOffset) this.twinOffset = item.end;
          return;
        }
        const fresh = joinParts(item.parts, item.size).subarray(covered);
        await twin.feed(fresh);
        // Twin write callbacks fired in order (RACE RULE for the ground
        // tracker, shared with T6's gate): ground tracks exactly what
        // the twin has parsed through, before the offset advances.
        this.ground.push(fresh);
        // An overtaken item sits behind skipped ones: the offset must not
        // step over those here (the resync after the resume moves it).
        if (!overtaken && item.end > this.twinOffset) this.twinOffset = item.end;
      })
      .catch((err: unknown) => {
        // Twin feed failed: latch broken so joins take the busy path
        // instead of losing the (twinOffset, head] gap.
        this.twinBroken = true;
        this.debugSink(`kb-tap ${this.session}: twin feed failed, latching broken: ${err instanceof Error ? err.message : String(err)}`);
      })
      .then(() => {
        this.twinInflight--;
      });
  }

  /**
   * Apply the stall bound to an open synchronized frame. Once the producer
   * has sent nothing at all for SYNC_STALL_MS the frame is ended: the
   * withholder's `CSI ? 2026 l` enters the stream like producer bytes
   * (ring-numbered, twin-fed in order, sent once to every live viewer), so
   * viewers paint what they hold, the twin leaves the mode (the seed
   * refuses a twin that is still in it) and the join gate opens once the
   * twin has parsed it. Nothing else is released: sync-frame bytes are
   * never held back, live viewers already have them. The frame end is not
   * producer output, so neither clock is touched. Returns whether a frame
   * was ended. Called by the join wait and by the stall timer; public so a
   * test can step the injected clock and apply the bound itself.
   *
   * Where the stream ends inside a sequence or a character, the frame end
   * would cut it: CAN goes first, which drops what the receivers have of it,
   * and the same bytes follow the frame end (unfinishedTail), so the rest
   * completes it as if nothing had come between. That is read from the
   * emitted stream itself, never from the join gate's ground tracker: the
   * tracker describes only what the twin has parsed and starts over at a
   * reseed, while live viewers hold every emitted byte. Only a string too
   * long to send again keeps its frame open. The twin may be behind: the
   * frame end queues behind its bytes.
   */
  endStalledSyncFrame(): boolean {
    if (!this.withholder.syncOn) return false;
    const producerSilentMs = this.now() - this.lastProducerAt;
    if (producerSilentMs < SYNC_STALL_MS) return false;
    const tail = this.unfinishedTail();
    const frameEnd = this.withholder.endStalledSync(tail.length > 0);
    if (frameEnd.length === 0) return false;
    this.debugSink(
      `kb-tap ${this.session}: synchronized frame stalled, ended at offset ${this.ring.head} ` +
        `producerSilentMs=${producerSilentMs} lastFeedAgoMs=${this.now() - this.lastFeedAt}`,
    );
    this.pushStream(tail.length === 0 ? frameEnd : Uint8Array.from([CAN, ...frameEnd, ...tail]), true);
    for (const conn of this.connections) this.serviceConnection(conn);
    return true;
  }

  /** The bytes of the sequence or character the emitted stream ends inside,
   * to put another receiver inside it too; empty between sequences, or when
   * the start is more than UNFINISHED_MAX back. Read from the ring when
   * asked, so nothing is tracked per byte, and once per head: a waiting join
   * asks on every turn. */
  private unfinishedTail(): Uint8Array {
    if (this.tailHead !== this.ring.head) {
      this.tailHead = this.ring.head;
      this.tail = this.readUnfinishedTail();
    }
    return this.tail;
  }

  private readUnfinishedTail(): Uint8Array {
    const none = new Uint8Array(0);
    const end = this.ring.read(Math.max(this.ring.tail, this.ring.head - UNFINISHED_MAX), UNFINISHED_MAX) ?? none;
    // An ESC starts anew in every parser state, so nothing before the last
    // one matters. Without one in reach the stream is between sequences, or
    // inside a string too long to send again: half a character at its end is
    // then not all that is unfinished.
    const esc = end.lastIndexOf(ESC);
    if (esc < 0 && this.withholder.midEmittedSequence()) return none;
    const ground = new GroundTracker();
    const byte = new Uint8Array(1);
    let start = end.length;
    for (let i = esc >= 0 ? esc : Math.max(0, end.length - 3); i < end.length; i++) {
      if (ground.atGround()) start = i;
      byte[0] = end[i];
      ground.push(byte);
    }
    if (ground.atGround()) return none;
    const tail = end.slice(start);
    // Inside a string (OSC, DCS, APC, SOS, PM) every byte is content. Inside
    // any other sequence a control character was carried out at once: sent
    // again, it would act twice.
    return tail.length > 1 && ']P_X^'.includes(String.fromCharCode(tail[1])) ? tail : tail.filter((b) => b >= 0x20 || b === ESC);
  }

  /** Whether the stream stops short of something the receivers wait for: the
   * rest of a sequence, of a character or of a synchronized frame. */
  get cutShort(): boolean {
    return this.withholder.syncOn || this.withholder.pending() > 0 || this.getStripPending() > 0 || !this.ground.atGround() || this.unfinishedTail().length > 0;
  }

  /** Live viewers have no join loop polling for them, so an open
   * synchronized frame keeps one scheduled check that re-applies the stall
   * bound. The scheduler only wakes the check: the decision reads the
   * injected clock. It re-arms while the frame stays open (the producer
   * sent something since, or the frame cannot be ended yet). */
  private armSyncStallTimer(): void {
    if (this.cancelSyncStallCheck !== null || !this.withholder.syncOn) return;
    const left = SYNC_STALL_MS - (this.now() - this.lastProducerAt);
    this.cancelSyncStallCheck = this.schedule(
      () => {
        this.cancelSyncStallCheck = null;
        this.endStalledSyncFrame();
        this.armSyncStallTimer();
      },
      // Rounded up: timers truncate a fractional delay, and a check that
      // fires a fraction early finds the bound not reached yet. Past the
      // bound with the frame still open means it cannot be ended yet (see
      // endStalledSyncFrame): look again one bound later.
      left > 0 ? Math.ceil(left) : SYNC_STALL_MS,
    );
  }

  /** Pause/resume twin feeding for reseeds: while paused, the twin is being
   * rebuilt and no join may read it (canSeed); on resume the gated chain
   * catches up and twinOffset advances to head. `capturedTo` (on resume, after
   * a reseed that worked) is the head at its capture: output that arrived
   * while the reseed waited for a quiet moment is not fed a second time.
   * Pair with drainTwinQueue() (below) for a true handover: the caller must
   * drain before the reseed resets the twin. */
  setTwinPaused(paused: boolean, capturedTo = 0): void {
    if (paused) {
      this.twinPaused = true;
      if (this.twinGate === null) {
        const { promise, resolve } = Promise.withResolvers<void>();
        this.resumeGate = resolve;
        this.twinGate = promise;
      }
    } else {
      this.twinPaused = false;
      this.capturedTo = capturedTo;
      this.resumeGate?.();
      this.resumeGate = null;
      this.twinGate = null;
      if (this.needsOffsetResync) void this.resyncTwinOffset();
    }
  }

  /** Once the chain is fully idle after a resume, the twin reflects the
   * capture/restore plus every post-B byte, so the parsed-byte counter can
   * resync to head (skipped pre-pause bytes are covered by the capture).
   * Re-checks idle after each await: new feeds re-arm the wait. */
  private async resyncTwinOffset(): Promise<void> {
    for (;;) {
      if (this.twinInflight === 0) {
        if (this.needsOffsetResync && !this.twinPaused && this.twin !== null) {
          this.twinOffset = this.ring.head;
          this.needsOffsetResync = false;
        }
        return;
      }
      await this.twinTail;
    }
  }

  /** Await every twin feed enqueued so far. Must be called synchronously
   * after setTwinPaused(true): the snapshot then covers exactly the
   * pre-pause items, which skip their twin leg instead of feeding after
   * the reseed's reset. Anything enqueued while paused is gated and is
   * not part of this snapshot. */
  async drainTwinQueue(): Promise<void> {
    await this.twinTail;
  }

  /** The Twin facade handed to the Reseeder: capture/restore feeds go
   * through the SAME ground tracker as the live chain, and reset()
   * resets it too, so a pre-reset mid-sequence state cannot leak across
   * a reseed. The Reseeder is the only user of this facade. */
  reseedTwin(): Twin {
    const twin = this.twin;
    if (twin === null) throw new Error('reseed without a twin');
    return {
      term: twin.term,
      serialize: twin.serialize,
      // Read when asked: the twin follows every grid change.
      get cols() {
        return twin.cols;
      },
      get rows() {
        return twin.rows;
      },
      widthPin: twin.widthPin,
      feed: async (b: Uint8Array | string) => {
        await twin.feed(b);
        this.ground.push(typeof b === 'string' ? new TextEncoder().encode(b) : b);
      },
      reset: () => {
        twin.reset();
        this.ground.reset();
      },
      resize: (c: number, r: number) => twin.resize(c, r),
      dispose: () => twin.dispose(),
      repliesDropped: () => twin.repliesDropped(),
      lineCount: (which: 'normal' | 'alt') => twin.lineCount(which),
    };
  }
  /** Apply a grid change (audit F6): the profile carries the new grid from
   * now on, the twin is resized IN ORDER with the bytes already queued for
   * it (never while earlier writes are still unparsed), and a `resize`
   * marker is stamped at the current head so every live viewer resizes at
   * exactly this point of the stream. A joiner waits for the queued twin
   * resize (`twinResizePending`), so its seed and its profile always agree.
   * A repeat of the current grid is a no-op (tmux may announce one resize
   * more than once). */
  setGrid(cols: number, rows: number): void {
    if (cols === this.cols && rows === this.rows) return;
    this.cols = cols;
    this.rows = rows;
    const twin = this.twin;
    if (twin !== null) {
      // Bytes after this point belong to the new grid: they must not join a
      // feed queued ahead of the resize.
      this.openTwinItem = null;
      this.twinResizePending++;
      this.twinTail = this.twinTail
        .then(() => {
          twin.resize(cols, rows);
        })
        .catch((err: unknown) => {
          // Same latch as a failed feed: joins take the busy path.
          this.twinBroken = true;
          this.debugSink(`kb-tap ${this.session}: twin resize failed, latching broken: ${err instanceof Error ? err.message : String(err)}`);
        })
        .then(() => {
          this.twinResizePending--;
        });
    }
    this.recordMarker((seq, offset) => encodeServerFrame({ t: 'resize', seq, offset, cols, rows }));
    // A marker only queues; a caught-up live viewer is serviced on the next
    // byte or drain. A grid change on an idle pane brings no byte, so the
    // marker would sit in `pending` and the open panel would keep the old
    // size. Service every live viewer now (a viewer that is behind keeps its
    // order: its marker waits for its own offset).
    for (const viewer of this.viewers.values()) this.serviceViewer(viewer);
  }

  /** Append the bytes that replace output the stream lost (reseed.ts
   * `catchUpBytes`). They are numbered, fed to the twin and sent like
   * producer bytes, so a live viewer, an unpark, a resume and a later join
   * agree. The withholder may still wait for the end of a sequence or a
   * synchronized frame that was lost: it starts over, on the screen the bytes
   * leave. */
  catchUp(bytes: Uint8Array, alt: boolean): void {
    this.withholder.flush();
    this.withholder.endStalledSync();
    this.withholder.setAlt(alt);
    this.pushStream(bytes, true);
    for (const conn of this.connections) this.serviceConnection(conn);
  }

  // ---------------------------------------------------------- join / resume

  /** While held, no screen is taken, for a join or an unpark (canSeed; busy at
   * the deadline): a tap that starts beside a running program has to learn the
   * pane first. */
  holdJoins(held: boolean): void {
    this.joinsHeld = held;
  }

  /** Synchronous join; `X = ring.head` captured atomically with registration.
   * Everything that can fail runs before the first frame is written. */
  joinNow(viewer: Viewer, kind: JoinKind): void {
    if (this.twin === null) throw new Error('join without a twin');
    const X = this.ring.head;
    // Never seed past what the twin parsed: setting sentOffset to head while
    // twinOffset lags would lose the (twinOffset, head] gap (audit F3).
    if (this.twinOffset !== X || this.twinBroken || this.twinResizePending > 0) throw new Error('join beyond twin offset');
    // The rest of an unfinished sequence comes as live bytes from X on.
    const tail = this.ground.atGround() ? new Uint8Array(0) : this.unfinishedTail();
    if (!this.ground.atGround() && tail.length === 0) throw new Error('inside a sequence too long to send again');
    const whole = PROFILE_SCROLLBACK[viewer.profile];
    const lines = kind === 'refresh' ? REFRESH_SCROLLBACK : Math.min(viewer.history ?? whole, whole);
    // Said only when lines are really missing: the viewer fetches them later,
    // and tells its reader until then.
    const partial = lines < whole && this.twin.lineCount('normal') - this.twin.rows > lines;
    const screen = this.makeSeed(this.twin, lines, X);
    const seed = tail.length === 0 ? screen : joinParts([screen, tail], screen.length + tail.length);
    // The seed carries the effect of every marker so far. An exit this viewer
    // is owed follows the seed, so the seed must not claim it.
    const mseq = viewer.owedExit === null ? this.ring.lastMarkerSeq : viewer.owedExit - 1;
    viewer.sentOffset = X;
    viewer.state = 'live';
    viewer.join = null;
    viewer.screenLost = false;
    viewer.catchingUp = true;
    viewer.seed = seed.length > 0 ? { bytes: seed, offset: X, pos: 0 } : null;
    this.oweMarkersAfter(viewer, mseq);
    const conn = viewer.connection;
    if (kind === 'full') {
      this.writeHello(viewer);
      this.writeProfile(viewer);
    } else {
      // The viewer kept its terminal and may have missed a grid change.
      this.writeText(conn, viewer.id, encodeServerFrame({ t: 'resize', seq: 0, offset: X, cols: this.cols, rows: this.rows }));
    }
    for (const def of this.defsByKey.values()) {
      this.writeText(conn, viewer.id, encodeServerFrame({ t: 'imagedef', seq: 0, id: def.id, gen: def.gen, sha256: def.sha256, mime: def.mime, w: def.w, h: def.h, cols: def.cols, rows: def.rows, offset: X }));
    }
    const seedFrame: ServerFrame = { t: 'seed', offset: X, len: seed.length, mseq };
    if (partial) seedFrame.partial = true;
    this.writeText(conn, viewer.id, encodeServerFrame(seedFrame));
    this.stats.joins++;
    this.serviceViewer(viewer);
  }

  private writeHello(viewer: Viewer): void {
    viewer.greeted = true;
    this.writeText(viewer.connection, viewer.id, encodeServerFrame({ t: 'hello', proto: 'kb-term/1', session: this.session, epoch: this.epoch, harness: this.harness, bound_sid: this.boundSid, viewer: viewer.id, pong: true, park: true }));
  }

  private writeProfile(viewer: Viewer): void {
    this.writeText(
      viewer.connection,
      viewer.id,
      encodeServerFrame({
        t: 'profile',
        xterm: '6.0.0',
        serialize: '0.14.0',
        width: 'unicode-graphemes@0.4.0',
        image: '0.9.0',
        cols: this.cols,
        rows: this.rows,
        scrollback: PROFILE_SCROLLBACK[viewer.profile],
        scroll_on_erase_in_display: true,
        cell_px_w: 9,
        cell_px_h: 18,
        theme: null,
      }),
    );
  }

  /** The viewer has every marker up to `mseq`: queue the ones after it. */
  private oweMarkersAfter(viewer: Viewer, mseq: number): void {
    viewer.sentMseq = mseq;
    viewer.pending = this.ring.markersAfter(mseq).map((m) => ({ offset: m.offset, frame: m.frame, seq: m.seq }));
    viewer.pendingBytes = viewer.pending.reduce((n, p) => n + p.frame.length, 0);
  }

  /** Start a tracked join (see the `pendingJoinCount` test seam). It replaces
   * whatever the viewer was doing: a join already waiting for it ends, and
   * nothing is sent to it until this one lands. */
  private startJoin(viewer: Viewer, kind: JoinKind): void {
    const join: JoinRequest = { kind };
    viewer.state = 'joining';
    viewer.join = join;
    // The queue below may hold the exit of a program that runs again by now.
    if (this.exitSeq === null) viewer.owedExit = null;
    viewer.seed = null;
    viewer.pending = [];
    viewer.pendingBytes = 0;
    const p = this.requestJoin(viewer, join);
    this.pendingJoins.add(p);
    const cleanup = () => {
      this.pendingJoins.delete(p);
    };
    // `requestJoin` itself reports failure by value; a stray rejection must
    // not surface as an unhandled rejection on this cleanup chain either.
    p.then(cleanup, cleanup);
    p.catch(() => {
      // A failed join surfaces as a busy/closed viewer; nothing to retry.
    });
  }

  /** One line naming every term of the busy decision (see requestJoin). */
  private busyStateLine(viewer: Viewer): string {
    return (
      `kb-tap ${this.session}: join busy viewer=${viewer.id} ` +
      `syncOn=${this.withholder.syncOn} twinOffset=${this.twinOffset} head=${this.ring.head} ` +
      `twinResizePending=${this.twinResizePending} twinBroken=${this.twinBroken} ` +
      `twinInflight=${this.twinInflight} twinPaused=${this.twinPaused} joinsHeld=${this.joinsHeld} needsOffsetResync=${this.needsOffsetResync} ` +
      `atGround=${this.ground.atGround()} stripPending=${this.getStripPending()} ` +
      // Two silences. `producerSilentMs` is the producer's own: sync stuck
      // on while it keeps growing means the producer stalled mid-frame, not
      // that the parser lost a byte. `lastFeedAgoMs` is the stream's: it
      // also grows while the producer is busy writing bytes the earlier
      // stages swallow (an image inside the frame), so growing alone it
      // names a busy producer, not a stalled one.
      `producerSilentMs=${this.now() - this.lastProducerAt} lastFeedAgoMs=${this.now() - this.lastFeedAt}`
    );
  }

  /** Every condition a seed needs: joins not held (holdJoins), twin parsed
   * through head (twinOffset is the parsed-byte counter), no resize queued for
   * it, no reseed rebuilding it (on an idle pane no offset shows that),
   * synchronized output off, and nothing unfinished: ground (not mid-escape),
   * no stripper-held bytes. Once the producer is stalled there is no end of
   * it to wait for: joinNow hands the viewer the unfinished bytes, and held
   * bytes reach it live. A quiet stream is not among the conditions, see
   * requestJoin. */
  private canSeed(now: number): boolean {
    const settled = (this.ground.atGround() && this.getStripPending() === 0) || now - this.lastProducerAt >= SYNC_STALL_MS;
    return !this.joinsHeld && !this.withholder.syncOn && !this.twinBroken && !this.twinPaused && this.twinOffset === this.ring.head && this.twinResizePending === 0 && settled;
  }

  /** Quiescence wait; only awaits, then runs the synchronous joinNow. */
  async requestJoin(viewer: Viewer, join: JoinRequest): Promise<{ ok: boolean; reason?: string }> {
    const start = this.now();
    const deadline = start + this.joinWaitMs;
    const acceptNoisyFrom = start + Math.min(NOISY_JOIN_WAIT_MS, this.joinWaitMs);
    let degraded = false;
    for (;;) {
      // A synchronized frame its producer abandoned ends at the stall bound
      // (SYNC_STALL_MS), so `syncOn` below means a frame the producer is
      // still writing, or a stalled one that cannot be ended yet. The frame
      // end is stream bytes: the gate opens once the twin has parsed them.
      this.endStalledSyncFrame();
      // The viewer may have gone away (viewer-close), been parked, or been
      // made live by a resumefrom during the wait: this join is then over
      // and must not send it anything.
      if (viewer.join !== join || this.viewers.get(viewer.id) !== viewer) return { ok: false, reason: 'gone' };
      const now = this.now();
      if (this.canSeed(now)) {
        if (now - this.lastFeedAt >= this.quiesceMs) break;
        // Never quiet, but everything a seed needs holds: the join is sound.
        if (now >= acceptNoisyFrom) {
          degraded = true;
          break;
        }
      } else if (now >= deadline) {
        // Say WHY: a busy join used to leave no trace, so repeated CI
        // failures could not name the stuck term.
        this.debugSink(this.busyStateLine(viewer));
        this.refuseJoin(viewer);
        return { ok: false, reason: 'busy' };
      }
      await sleep(Math.min(10, Math.max(1, deadline - now)));
    }
    try {
      this.joinNow(viewer, join.kind);
    } catch (err) {
      // The seed could not be built (a character set it cannot restore, no
      // twin). The client has to hear that, or it waits for its own timeout.
      this.debugSink(`kb-tap ${this.session}: join failed viewer=${viewer.id}: ${err instanceof Error ? err.message : String(err)}`);
      this.refuseJoin(viewer);
      return { ok: false, reason: 'error' };
    }
    if (degraded) this.stats.degradedJoins++;
    return { ok: true };
  }

  /** Answer a join that cannot be served with error{busy} and end it: the
   * viewer is closed, and its connection too once no viewer remains on it.
   * The caller logs why. */
  private refuseJoin(viewer: Viewer): void {
    const conn = viewer.connection;
    // Without a screen, a viewer that was watching must still learn that the
    // program ended; one that never got its hello may not get another frame
    // ahead of it.
    if (viewer.greeted && viewer.owedExit !== null) {
      const exit = this.ring.markersAfter(viewer.owedExit - 1).at(0);
      if (exit !== undefined) this.writeText(conn, viewer.id, exit.frame);
    }
    this.writeText(conn, viewer.id, encodeServerFrame({ t: 'error', code: 'busy', msg: 'join deferred: frame in progress' }));
    this.closeViewer(viewer);
    this.closeWhenEmpty(conn);
  }

  // --------------------------------------------------------- park / unpark

  /**
   * Stop sending to a viewer nobody looks at. Its place in the stream stays
   * (`sentOffset`, `sentMseq`: everything before them was handed to an
   * ordered transport), queued frames are dropped, and it can no longer fall
   * behind. By state:
   *  - live: parked, nothing is sent;
   *  - live with its seed still going out: the rest of the seed is dropped,
   *    so unpark brings a new screen;
   *  - waiting for its first screen: `hello` and `profile` go out now (hello
   *    is the first frame of every join), unpark brings the screen;
   *  - waiting for a screen after an unpark: back to parked, nothing is sent;
   *  - parked: nothing changes.
   * A viewer that is still owed an exit is not parked: the exit is on its way
   * and must reach it.
   */
  private park(viewer: Viewer): void {
    if (viewer.state === 'parked' || viewer.owedExit !== null) return;
    if (viewer.join?.kind === 'full') {
      this.writeHello(viewer);
      this.writeProfile(viewer);
      viewer.screenLost = true;
    }
    if (viewer.seed !== null) viewer.screenLost = true;
    viewer.state = 'parked';
    viewer.join = null;
    viewer.seed = null;
    viewer.catchingUp = false;
    viewer.pending = [];
    viewer.pendingBytes = 0;
  }

  /** Send again. A viewer that is not parked is left alone. One that missed
   * little gets the missed bytes and markers in stream order, with no frame
   * ahead of them; any other gets the current screen through the join gate. */
  private unpark(viewer: Viewer): void {
    if (viewer.state !== 'parked') return;
    const limit = this.withholder.alt ? UNPARK_REPLAY_LIMIT_ALT : UNPARK_REPLAY_LIMIT;
    if (viewer.screenLost || viewer.sentOffset < this.ring.tail || this.ring.head - viewer.sentOffset > limit) {
      this.startJoin(viewer, 'refresh');
      return;
    }
    viewer.state = 'live';
    this.oweMarkersAfter(viewer, viewer.sentMseq);
    this.serviceViewer(viewer);
  }

  /** The resume decision table (one row per brief rule 5). The request says
   * where the viewer is, whatever it was doing: it ends a park and replaces a
   * waiting join. A seed that is still going out is finished first, as the
   * viewer counts its bytes. */
  handleResume(viewer: Viewer, offset: number, mseq: number, epoch: string): void {
    if (epoch !== this.epoch) {
      this.startJoin(viewer, 'full');
      return;
    }
    // Before any full join below: the viewer was there before the program
    // ended, so a seed instead of a replay must not hide the end from it.
    viewer.owedExit = this.exitSeq !== null && this.exitSeq > mseq ? this.exitSeq : null;
    if (offset > this.ring.head) {
      this.writeText(viewer.connection, viewer.id, encodeServerFrame({ t: 'error', code: 'offset-ahead', msg: 'resume offset ahead of stream' }));
      this.startJoin(viewer, 'full');
      return;
    }
    if (offset < this.ring.tail || this.ring.head - offset > LAG_LIMIT) {
      this.startJoin(viewer, 'full');
      return;
    }
    // In range, synchronous registration: hello only, then replay.
    const from = Math.max(this.ring.tail, offset - Math.max(0, this.rewind));
    viewer.sentOffset = from;
    // Replay exactly markersAfter(mseq), in order. No offset filter: a
    // marker with offset < from but seq > mseq was never applied by this
    // viewer and is still owed (serviceViewer emits it before the first
    // byte at `from` because its offset <= sentOffset).
    this.oweMarkersAfter(viewer, mseq);
    viewer.state = 'live';
    viewer.join = null;
    viewer.screenLost = false;
    this.writeHello(viewer);
    this.serviceViewer(viewer);
  }

  // ------------------------------------------------------------ connection IO

  /** Attach a transport (the real unix socket in production, a mock in tests). */
  attachTransport(transport: Transport): Connection {
    const conn: Connection = { transport, viewers: new Set(), decoder: new EnvelopeDecoder(), pendingBacklog: 0, blocked: false, closed: false };
    this.connections.add(conn);
    transport.onDrain(() => {
      conn.pendingBacklog = 0;
      conn.blocked = false;
      if (!conn.closed) this.serviceConnection(conn);
    });
    transport.onClose(() => this.closeConnection(conn));
    return conn;
  }

  private serviceConnection(conn: Connection): void {
    if (conn.closed) return;
    for (const id of [...conn.viewers]) {
      const viewer = this.viewers.get(id);
      if (viewer === undefined) continue;
      this.serviceViewer(viewer);
      if (conn.closed) return;
    }
  }

  private serviceViewer(viewer: Viewer): void {
    if (viewer.state !== 'live') return;
    const conn = viewer.connection;
    if (conn.closed) return;
    for (;;) {
      const lag = this.ring.head - viewer.sentOffset;
      if (viewer.seed === null && lag <= LAG_LIMIT) viewer.catchingUp = false;
      if (lag > (viewer.catchingUp ? SEED_LAG_LIMIT : LAG_LIMIT) || viewer.sentOffset < this.ring.tail) {
        this.dropViewer(viewer, 'too-far-behind');
        return;
      }
      // Pending control bytes (clipboards, markers) do not advance ring
      // head, so the lag check above cannot see them. A blocked viewer
      // would otherwise accumulate them without bound; account them
      // under the same 8 MiB budget and drop on overflow.
      if (viewer.pendingBytes > LAG_LIMIT) {
        this.dropViewer(viewer, 'too-far-behind');
        return;
      }
      if (conn.pendingBacklog > LAG_LIMIT) {
        for (const id of [...conn.viewers]) {
          const v = this.viewers.get(id);
          if (v !== undefined) this.dropViewer(v, 'too-far-behind');
        }
        return;
      }
      if (conn.blocked) return;
      const seed = viewer.seed;
      if (seed !== null) {
        const from = seed.pos;
        seed.pos = Math.min(seed.bytes.length, from + LIVE_CHUNK);
        if (seed.pos === seed.bytes.length) viewer.seed = null;
        // Not backlog: a seed is as long as the history, however fast the
        // viewer reads, and the next step waits for the drain anyway.
        if (!this.writeSeed(conn, viewer.id, seed.offset, seed.bytes.subarray(from, seed.pos))) return;
        continue;
      }
      const next = viewer.pending[0];
      if (next !== undefined && next.offset <= viewer.sentOffset) {
        viewer.pending.shift();
        viewer.pendingBytes -= next.frame.length;
        if (next.seq !== null) {
          viewer.sentMseq = next.seq;
          if (next.seq === viewer.owedExit) viewer.owedExit = null;
        }
        if (!this.writeText(conn, viewer.id, next.frame)) return;
        continue;
      }
      // Stop at the next control frame: a viewer that is catching up must
      // resize before the bytes written for the new grid, not after them.
      const room = next === undefined ? LIVE_CHUNK : Math.min(LIVE_CHUNK, next.offset - viewer.sentOffset);
      const bytes = this.ring.read(viewer.sentOffset, room);
      if (bytes !== null && bytes.length > 0) {
        // Commit the handoff BEFORE honouring the pause signal: under the
        // Transport contract write() always hands the bytes off, so a
        // drained re-service must not re-read (and re-write) this range.
        // (The marker path above already shifts before write for the same
        // reason.) `blocked` in write() is the pause signal only.
        const ok = this.writeBinary(conn, viewer.id, viewer.sentOffset, bytes);
        viewer.sentOffset += bytes.length;
        if (!ok) return;
        continue;
      }
      return;
    }
  }

  private writeText(conn: Connection, id: string, frame: string): boolean {
    return this.write(conn, encodeEnvelope(ENV_TEXT, wrapS2C(id, Buffer.from(frame, 'utf-8'))));
  }

  private writeBinary(conn: Connection, id: string, offset: number, payload: Uint8Array): boolean {
    return this.write(conn, encodeEnvelope(ENV_BINARY, wrapS2C(id, encodeBinaryFrame(offset, payload))));
  }

  /** One step of a seed: blocks the connection like any refused write, but
   * adds nothing to its backlog. */
  private writeSeed(conn: Connection, id: string, offset: number, payload: Uint8Array): boolean {
    const accepted = conn.transport.write(encodeEnvelope(ENV_BINARY, wrapS2C(id, encodeBinaryFrame(offset, payload))));
    if (!accepted) conn.blocked = true;
    return accepted;
  }

  private write(conn: Connection, buf: Uint8Array): boolean {
    // Backlog = bytes buffered in the socket but not yet flushed: only a
    // write that returns false (Node's backpressure signal, followed by a
    // 'drain') adds anything. The bytes are already handed off (see the
    // Transport contract); `blocked` is the pause signal only. Accepted
    // bytes are flushed by the socket and must not accumulate over the
    // connection's lifetime.
    const accepted = conn.transport.write(buf);
    if (!accepted) {
      conn.pendingBacklog += buf.length;
      conn.blocked = true;
    }
    return accepted;
  }

  private dropViewer(viewer: Viewer, code: string): void {
    const conn = viewer.connection;
    try {
      this.writeText(conn, viewer.id, encodeServerFrame({ t: 'error', code, msg: `viewer dropped: ${code}` }));
    } catch {
      // Transport already gone; the close below still unregisters the viewer.
    }
    this.closeViewer(viewer);
    // A dropped viewer gets nothing more: an open socket would look to its
    // client like a terminal that went silent.
    this.closeWhenEmpty(conn);
  }

  /** End a connection whose last viewer was refused or dropped, so the client
   * sees the error frame and then the close. */
  private closeWhenEmpty(conn: Connection): void {
    if (conn.viewers.size === 0) conn.transport.close();
  }

  private closeViewer(viewer: Viewer): void {
    viewer.connection.viewers.delete(viewer.id);
    this.viewers.delete(viewer.id);
  }

  private closeConnection(conn: Connection): void {
    if (conn.closed) return;
    conn.closed = true;
    for (const id of [...conn.viewers]) this.viewers.delete(id);
    conn.viewers.clear();
    this.connections.delete(conn);
  }

  private handleEnvelope(conn: Connection, env: Envelope): void {
    // Single-validator parsing: wire.decodeTextFrame enforces the required
    // fields plus onlyKeys (Rust deny_unknown_fields) for client/control
    // frames, so a viewer-open with an unknown field (or a resumefrom with
    // trailing junk) is a FrameError here exactly as in wire.decodeTextFrame
    // and Rust -- no second hand-rolled validator to drift. A FrameError
    // propagates to feedTransport, which closes only this offender; an
    // unknown `t` and a known frame of the other family are ignored (no
    // reply), as before.
    if (env.kind === ENV_CONTROL) {
      const decoded = decodeTextFrame(Buffer.from(env.body).toString('utf-8'));
      if (decoded.kind === 'unknown') return;
      const msg = decoded.frame as ControlMessage;
      if (msg.t !== 'viewer-open' && msg.t !== 'viewer-close' && msg.t !== 'typed' && msg.t !== 'stats') return;
      this.handleControl(conn, msg);
      return;
    }
    if (env.kind !== ENV_TEXT) return;
    const { id, frame } = parseS2C(env.body);
    const decoded = decodeTextFrame(Buffer.from(frame).toString('utf-8'));
    if (decoded.kind === 'unknown') return;
    const f = decoded.frame;
    if (f.t === 'resumefrom') {
      const viewer = this.viewers.get(id);
      if (viewer === undefined) return;
      this.handleResume(viewer, validOffset(f.offset, 'offset'), validOffset(f.mseq, 'mseq'), validEpoch(f.epoch));
      return;
    }
    if (f.t === 'ping') {
      // Liveness probe (FUTERMLIVE): answer THIS viewer only, once it had its
      // hello (no frame may go ahead of that one). A parked viewer is answered
      // too: the probe is how its client knows the socket still works. A pong
      // rides the same envelope path as every text frame.
      const viewer = this.viewers.get(id);
      if (viewer !== undefined && viewer.greeted) this.writeText(viewer.connection, viewer.id, encodeServerFrame({ t: 'pong' }));
      return;
    }
    if (f.t === 'park' || f.t === 'unpark') {
      const viewer = this.viewers.get(id);
      if (viewer === undefined) return;
      if (f.t === 'park') this.park(viewer);
      else this.unpark(viewer);
      return;
    }
    // Any other C->S text frame: accepted, no reply.
  }

  private handleControl(conn: Connection, msg: ControlMessage): void {
    // msg passed wire.decodeTextFrame in handleEnvelope (required fields and
    // types checked); the id-length/profile checks below are still needed
    // because the wire validator does not bound the viewer-id length.
    if (msg.t === 'viewer-open') {
      const id = validViewerId((msg as { viewer?: unknown }).viewer, 'viewer-open');
      const profile = (msg as { profile?: unknown }).profile;
      if (profile !== 'desktop' && profile !== 'phone') {
        throw new FrameError('bad-frame: viewer-open.profile must be desktop|phone');
      }
      const rawResume = (msg as { resume?: unknown }).resume;
      let resume: { offset: number; mseq: number; epoch: string } | null = null;
      // A missing resume means a fresh join (Rust Option<ResumeInfo>).
      if (rawResume !== null && rawResume !== undefined) {
        if (typeof rawResume !== 'object' || rawResume === null) {
          throw new FrameError('bad-frame: viewer-open.resume must be null or an object');
        }
        const r = rawResume as { offset?: unknown; mseq?: unknown; epoch?: unknown };
        resume = { offset: validOffset(r.offset, 'resume.offset'), mseq: validOffset(r.mseq, 'resume.mseq'), epoch: validEpoch(r.epoch) };
      }
      // On a resume too: it may still end in a full join.
      const history = msg.history ?? null;
      const existing = this.viewers.get(id);
      if (existing !== undefined) {
        existing.connection.viewers.delete(id);
      }
      const viewer: Viewer = {
        id,
        profile,
        history,
        connection: conn,
        sentOffset: 0,
        // Never typed: -Infinity keeps the clipboard window closed even on
        // tiny fake clocks (a 0 sentinel would fake a recent typing there).
        lastTypedAt: -Infinity,
        pending: [],
        pendingBytes: 0,
        state: 'joining',
        join: null,
        seed: null,
        catchingUp: false,
        sentMseq: 0,
        greeted: false,
        screenLost: false,
        owedExit: null,
      };
      this.viewers.set(id, viewer);
      conn.viewers.add(id);
      if (resume === null) {
        this.startJoin(viewer, 'full');
      } else {
        this.handleResume(viewer, resume.offset, resume.mseq, resume.epoch);
      }
      return;
    }
    if (msg.t === 'viewer-close') {
      const id = validViewerId((msg as { viewer?: unknown }).viewer, 'viewer-close');
      const viewer = this.viewers.get(id);
      if (viewer !== undefined) this.closeViewer(viewer);
      return;
    }
    if (msg.t === 'typed') {
      const id = validViewerId((msg as { viewer?: unknown }).viewer, 'typed');
      const viewer = this.viewers.get(id);
      if (viewer !== undefined) viewer.lastTypedAt = this.now();
      return;
    }
    if (msg.t === 'stats') {
      if (!this.testMode) return;
      const body: StatsResponse = { t: 'stats', joins: this.stats.joins, degradedJoins: this.stats.degradedJoins, viewers: this.viewers.size };
      conn.transport.write(encodeEnvelope(ENV_CONTROL, Buffer.from(encodeStatsResponse(body), 'utf-8')));
    }
  }

  /** Feed raw bytes into one attached connection (the socket data path). A
   * malformed or oversize envelope closes only this connection. */
  feedTransport(conn: Connection, chunk: Uint8Array): void {
    try {
      for (const env of conn.decoder.push(chunk)) this.handleEnvelope(conn, env);
    } catch {
      conn.transport.close();
      this.closeConnection(conn);
    }
  }

  // ------------------------------------------------------------- real socket

  /**
   * Brief section 6: remove a stale socket file on boot only if nothing
   * answers on it. If a live tap answers, refuse (never steal its path).
   */
  private async refuseWhenLive(): Promise<void> {
    const { promise, resolve } = Promise.withResolvers<boolean>();
    const probe = connect(this.sockPath);
    const done = (v: boolean) => {
      probe.destroy();
      resolve(v);
    };
    probe.once('connect', () => done(true));
    probe.once('error', () => done(false));
    // No answer within 2 s: assume live; the refusal is the safe side.
    probe.setTimeout(2000, () => done(true));
    const live = await promise;
    if (live) throw new Error(`tap socket ${this.sockPath} is served by a live tap`);
    try {
      unlinkSync(this.sockPath);
    } catch {
      // No stale socket: fresh boot.
    }
  }

  /** Listen on `${runDir}/s/<session>/tap.sock` with mode 0600. */
  async listen(): Promise<void> {
    mkdirSync(pathJoin(this.sockPath, '..'), { recursive: true });
    await this.refuseWhenLive();
    const previous = process.umask();
    process.umask(0o177); // no wider-mode window: 0600 from birth
    try {
      const { promise, resolve, reject } = Promise.withResolvers<void>();
      this.server = createServer((socket: Socket) => {
        socket.on('error', () => socket.destroy());
        const transport = new NetTransport(socket);
        const conn = this.attachTransport(transport);
        socket.on('data', (chunk: Buffer) => {
          try {
            this.feedTransport(conn, chunk);
          } catch {
            // feedTransport already closes only the offender; this is belt
            // and braces against an unexpected throw.
            try {
              conn.transport.close();
            } catch {
              // Already gone.
            }
            this.closeConnection(conn);
          }
        });
      });
      this.server.on('error', reject);
      this.server.listen(this.sockPath, () => {
        this.server?.off('error', reject);
        resolve();
      });
      await promise;
    } finally {
      process.umask(previous);
    }
    try {
      chmodSync(this.sockPath, 0o600);
    } catch {
      // umask already guarantees the mode; chmod is belt and braces.
    }
  }

  async close(): Promise<void> {
    this.cancelSyncStallCheck?.();
    this.cancelSyncStallCheck = null;
    for (const conn of [...this.connections]) {
      try {
        conn.transport.close();
      } catch {
        // Already gone.
      }
      conn.closed = true;
    }
    this.connections.clear();
    this.viewers.clear();
    const server = this.server;
    this.server = null;
    if (server !== null) {
      await new Promise<void>((resolve) => server.close(() => resolve()));
      try {
        unlinkSync(this.sockPath);
      } catch {
        // Already removed.
      }
    }
  }
}
