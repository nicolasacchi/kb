// SseCore — per-daemon connection manager, context-agnostic (no DOM, no
// localStorage, no React). Hosted EITHER inline in a tab (direct mode)
// or inside the SharedWorker (SW2) — one code path, two hosts. The host
// supplies a CursorStore (localStorage-backed in tabs, in-memory in the
// worker) and consumes a CoreSink.
//
// One unfiltered `/api/events` stream per daemon. No `?types=` filter:
// the old MAIN_EVENT_TYPES list existed to spare idle tabs the 1Hz
// metrics tick, but it forced every new daemon event type to be listed
// client-side or live updates silently no-op'd. With a single shared
// stream the tick is one tiny frame per second — the core delivers every
// frame, and the hosts keep the tick from tabs that show nothing of it.
//
// Backoff: initial 1s, doubles per transport failure to 30s cap (±25%
// jitter, applied to the delay actually slept — the doubling sequence
// itself, and the cap, stay exact so backoff tests can assert on them),
// resets on a successful (re)connect. A LOGIN answer (see CT below) lets the
// same doubling go on to 5 min: only a person signing in can end it, so hosts
// call `wake()` when one may just have. Reconnects resume via
// `?last_event_id=` from the CursorStore; a server `gap` frame (cursor
// fell out of the ring / daemon restarted) clears the cursor and emits
// resync — the events in between are unknowable, consumers refetch
// wholesale.
//
// A connection can be dead without an error: the machine slept, the network
// changed, a proxy holds the socket. The daemon sends a tick a second and a
// keep-alive comment every 15 s, so one that brings no byte for `SILENT_MS`
// is cut and opened again. `wake()` looks at that at once, because the timers
// of a page that was away may not have run.
//
// CT — a reconnect response that LOOKS auth-shaped (401/403, a redirect
// to a different origin, or a 2xx that isn't actually an event stream —
// a forward-auth login page) sets `authSuspect` on the snapshot instead
// of the generic "reconnecting" story. Such an answer also raises the backoff
// cap (above); every other failure keeps the 30s one. A redirect to another
// origin that sends no CORS headers rejects the fetch, so it reads as a
// network error and keeps the short cap.

import { TICK_EVENT, type DaemonSnapshot, type EventEnvelope } from "./protocol";
import { readSseStream, type SseFrame } from "./stream";

const BACKOFF_INITIAL_MS = 1000;
const BACKOFF_MAX_MS = 30_000;
/// No byte for this long: the connection is dead (keep-alive is 15 s).
const SILENT_MS = 20_000;
/// Wakes this close together are one return of the person (visible + focus).
const RETURN_MS = 2_000;
/// `wake()` never starts an attempt sooner than this after the last one.
const WAKE_FLOOR_MS = 1_000;
/// The cap while the answer is a login one. A page left open with an expired
/// session would otherwise ask every few seconds for hours.
const LOGIN_BACKOFF_MAX_MS = 5 * 60_000;
/// ±25% jitter on the slept delay — thundering-herd insurance for a fleet
/// of tabs/daemons that all failed at the same instant (a daemon bounce,
/// a network blip). The random source (`SseCore`'s `random` option) is
/// injectable so tests can pin the spread instead of asserting a range.
const JITTER_SPREAD = 0.5; // delay * (0.75 .. 1.25)
const JITTER_FLOOR = 0.75;

/// Where resume cursors live. Tabs (direct mode) persist to localStorage
/// `kb:lid:<url>` so a reload resumes; the worker keeps them in memory
/// (it outlives reloads) with tabs mirroring for cold starts.
export type CursorStore = {
  get(url: string): string | null;
  set(url: string, id: string): void;
  clear(url: string): void;
};

export function memoryCursorStore(
  seed?: Record<string, string>,
): CursorStore {
  const map = new Map<string, string>(Object.entries(seed ?? {}));
  return {
    get: (url) => map.get(url) ?? null,
    set: (url, id) => void map.set(url, id),
    clear: (url) => void map.delete(url),
  };
}

export type CoreSink = {
  /// Every frame, unfiltered (including synthetic lag/gap).
  event(e: EventEnvelope): void;
  /// Per-daemon snapshot on connect/disconnect and on tracked events
  /// (the ones that change the reducer's scalars).
  status(s: DaemonSnapshot): void;
  /// Server gap — cursor already cleared; consumers refetch wholesale.
  resync(daemonUrl: string): void;
};

/// Event types whose presence affects the status reducer. Everything
/// else flows through `sink.event` untouched.
const TRACKED_TYPES = new Set([
  "index.start",
  "index.file",
  "index.embedding",
  "index.complete",
  "artifact.indexed",
  "error",
  "error.dismissed",
  "error.fixed",
  "comments.updated",
]);

type DaemonState = {
  url: string;
  abort: AbortController | null;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  backoff: number;
  /// The LAST attempt got a login answer. Unlike `authSuspect`, a network
  /// error clears it: only this one is waited out longer and cut by `wake()`.
  loginRefused: boolean;
  connected: boolean;
  /// The last byte of the open attempt; its start before the first one.
  heardAt: number;
  /// When the last attempt began, and when the next one is due.
  triedAt: number;
  retryAt: number;
  silence: ReturnType<typeof setTimeout> | null;
  /// This core cut the open attempt because it was silent: retry it.
  lost: boolean;
  lastEventAt: number | null;
  /// The id of the newest tick, while nothing newer than it has arrived: where
  /// a reconnect resumes from, held here so that no tick writes the store.
  tickId: string | null;
  runs: Set<string>;
  inFlight: number;
  openErrors: number;
  /// Latest open-count per artifact (comments.updated); the snapshot
  /// exposes the sum so a re-emit can't double-count.
  openCommentsByArtifact: Map<string, number>;
  /// CT — see the module-doc note above. Cleared on a genuine connect.
  authSuspect: boolean;
};

/// See the CT module-doc note above. Only the redirect/status checks are
/// unconditional (a real 401/403, or a redirect that lands on a
/// different origin, is auth-shaped no matter what); the content-type
/// check is scoped to `res.ok` so an ordinary 5xx (a daemon crash, not a
/// login page) never gets mislabeled. The answer picks the banner's words AND
/// the retry cap (up to 5 min, cut short by `wake()`): widening it to a plain
/// outage would say "reload to sign in" and slow that outage's reconnect.
function isAuthSuspect(res: Response, requestUrl: string): boolean {
  if (res.status === 401 || res.status === 403) return true;
  if (res.redirected && !sameOrigin(res.url, requestUrl)) return true;
  if (res.ok) {
    const ct = res.headers.get("content-type") ?? "";
    if (!ct.toLowerCase().includes("text/event-stream")) return true;
  }
  return false;
}

function sameOrigin(a: string, b: string): boolean {
  try {
    return new URL(a).origin === new URL(b, a).origin;
  } catch {
    return true; // can't tell — don't flag on a malformed URL
  }
}

export class SseCore {
  private daemons = new Map<string, DaemonState>();
  private cursors: CursorStore;
  private sink: CoreSink;
  private fetchImpl: typeof fetch;
  private stopped = false;
  private returnedAt = Number.NEGATIVE_INFINITY;
  /// Injectable so backoff-jitter tests can pin the spread instead of
  /// asserting on a range.
  private random: () => number;

  constructor(opts: {
    cursors: CursorStore;
    sink: CoreSink;
    fetchImpl?: typeof fetch;
    random?: () => number;
  }) {
    this.cursors = opts.cursors;
    this.sink = opts.sink;
    this.fetchImpl = opts.fetchImpl ?? fetch.bind(globalThis);
    this.random = opts.random ?? Math.random;
  }

  /// Bring connections in line with the URL list — open new ones, close
  /// removed ones, leave existing ones alone. Emits a status snapshot
  /// for each newly added daemon so consumers render rows immediately.
  setDaemons(urls: string[]) {
    const want = new Set(urls);
    for (const url of Array.from(this.daemons.keys())) {
      if (!want.has(url)) this.disconnectOne(url);
    }
    for (const url of urls) {
      if (!this.daemons.has(url)) this.connectOne(url);
    }
  }

  stop() {
    this.stopped = true;
    for (const url of Array.from(this.daemons.keys())) {
      this.disconnectOne(url);
    }
  }

  /// The page is back in front of a person, or the network returned: cut every
  /// connection that went silent, and try now every daemon that is being waited
  /// for. The backoff is not reset, so a session that is still expired (or a
  /// daemon that is still down) goes on waiting as long as before. An ordinary
  /// wait is cut once per return and never within a second of its last attempt.
  wake() {
    const now = Date.now();
    const again = now - this.returnedAt >= RETURN_MS;
    if (again) this.returnedAt = now;
    for (const state of this.daemons.values()) {
      if (!state.reconnectTimer) {
        this.checkSilence(state);
        continue;
      }
      if (state.loginRefused) this.retryIn(state, 0);
      else if (again) {
        const wait = Math.max(0, state.triedAt + WAKE_FLOOR_MS - now);
        if (now + wait < state.retryAt) this.retryIn(state, wait);
      }
    }
  }

  private retryIn(state: DaemonState, delay: number) {
    if (state.reconnectTimer) clearTimeout(state.reconnectTimer);
    state.reconnectTimer = null;
    state.retryAt = Date.now() + delay;
    if (delay === 0) {
      void this.pump(state);
      return;
    }
    state.reconnectTimer = setTimeout(() => {
      state.reconnectTimer = null;
      void this.pump(state);
    }, delay);
  }

  /// Cut the open attempt when nothing was heard for too long, else look again
  /// when that could be so. One timer per attempt, not one per byte.
  private checkSilence(state: DaemonState) {
    if (state.silence) clearTimeout(state.silence);
    state.silence = null;
    if (!state.abort || state.abort.signal.aborted) return;
    const left = state.heardAt + SILENT_MS - Date.now();
    if (left <= 0) {
      state.lost = true;
      state.abort.abort();
      return;
    }
    state.silence = setTimeout(() => this.checkSilence(state), left);
  }

  snapshots(): DaemonSnapshot[] {
    return Array.from(this.daemons.values(), (s) => this.snapshot(s));
  }

  private connectOne(url: string) {
    const state: DaemonState = {
      url,
      abort: null,
      reconnectTimer: null,
      backoff: BACKOFF_INITIAL_MS,
      loginRefused: false,
      connected: false,
      heardAt: 0,
      triedAt: 0,
      retryAt: 0,
      silence: null,
      lost: false,
      lastEventAt: null,
      tickId: null,
      runs: new Set(),
      inFlight: 0,
      openErrors: 0,
      openCommentsByArtifact: new Map(),
      authSuspect: false,
    };
    this.daemons.set(url, state);
    this.sink.status(this.snapshot(state));
    void this.pump(state);
  }

  private disconnectOne(url: string) {
    const state = this.daemons.get(url);
    if (!state) return;
    this.daemons.delete(url);
    state.abort?.abort();
    if (state.reconnectTimer) clearTimeout(state.reconnectTimer);
    if (state.silence) clearTimeout(state.silence);
  }

  /// One connection attempt: fetch the stream, drain frames until the
  /// server ends it, the network drops or it goes silent, then schedule a
  /// retry. An abort from disconnectOne/stop ends the pump silently.
  private async pump(state: DaemonState) {
    const ac = new AbortController();
    state.abort = ac;
    state.lost = false;
    state.triedAt = state.heardAt = Date.now();
    this.checkSilence(state);
    const lid = state.tickId ?? this.cursors.get(state.url);
    const url =
      `${state.url}/api/events` +
      (lid ? `?last_event_id=${encodeURIComponent(lid)}` : "");
    let refused = false;
    try {
      // `same-origin`, NOT `omit`: a cookie-auth reverse proxy (prod's
      // traefik+Authelia forward-auth) 401s a cookie-less /api/events, which
      // silently killed EVERY live update on a deployed daemon — the
      // EventSource this replaced (SW0) always sent same-origin cookies.
      // Cross-origin fleet daemons stay cookie-less either way, so the
      // daemon's CORS layer never needs Access-Control-Allow-Credentials.
      const res = await this.fetchImpl(url, {
        signal: ac.signal,
        headers: { accept: "text/event-stream" },
        cache: "no-store",
        credentials: "same-origin",
      });
      const suspect = isAuthSuspect(res, url);
      refused = suspect;
      if (suspect !== state.authSuspect) {
        // A failing daemon retries silently (no status delta to report);
        // an auth-shaped flip is surfaced immediately even though this
        // attempt is ABOUT to fail the same way every other failure does
        // — the UI needs to know within one attempt, not just on the
        // eventual connected→disconnected transition below (which never
        // fires at all for a daemon that was never connected yet).
        state.authSuspect = suspect;
        this.sink.status(this.snapshot(state));
      }
      if (!res.ok || !res.body || suspect) {
        throw new Error(`sse fetch ${res.status}`);
      }
      state.connected = true;
      state.backoff = BACKOFF_INITIAL_MS;
      this.sink.status(this.snapshot(state));
      await readSseStream(res.body, (frame) => this.handleFrame(state, frame), () => {
        state.heardAt = Date.now();
      });
      // Stream ended cleanly — daemon shutting down (take_until closes
      // SSE on SIGTERM). Fall through to the reconnect path.
    } catch {
      // Network error, non-2xx, or abort.
    }
    if (this.stopped || this.daemons.get(state.url) !== state || (ac.signal.aborted && !state.lost)) {
      return; // intentional teardown
    }
    if (state.silence) clearTimeout(state.silence);
    state.silence = null;
    state.abort = null;
    if (state.connected) {
      state.connected = false;
      this.sink.status(this.snapshot(state));
    }
    state.loginRefused = refused;
    const cap = refused ? LOGIN_BACKOFF_MAX_MS : BACKOFF_MAX_MS;
    // A network error after a long login wait is back under the 30s cap at once.
    const wait = Math.min(state.backoff, cap);
    // Jitter the SLEPT delay only — `state.backoff` itself keeps doubling
    // on the exact sequence (1s, 2s, 4s, … up to the cap) so a caller
    // inspecting/asserting on it (and the next attempt's OWN jitter
    // range) stays predictable; only the wall-clock wait a fleet of
    // tabs/daemons actually sleeps gets spread, so they don't all retry
    // in lockstep.
    const delay = Math.round(
      wait * (JITTER_FLOOR + this.random() * JITTER_SPREAD),
    );
    state.backoff = Math.min(wait * 2, cap);
    this.retryIn(state, delay);
  }

  private handleFrame(state: DaemonState, frame: SseFrame) {
    state.lastEventAt = Date.now();
    if (frame.event === "gap") {
      // Cursor fell out of the daemon's replay ring (long disconnect) or
      // is ahead of everything the daemon knows (daemon restarted). The
      // events in between are unknowable: drop the cursor so the next
      // (re)connect starts clean, and tell consumers to refetch.
      this.cursors.clear(state.url);
      state.tickId = null;
      this.sink.event(this.envelope(state, frame, parseLoose(frame.data)));
      this.sink.resync(state.url);
      return;
    }
    if (frame.event === "lag") {
      this.sink.event(this.envelope(state, frame, parseLoose(frame.data)));
      return;
    }
    // Regular daemon envelope: {v, ts, payload}. Single stream → every
    // frame advances the resume cursor (the old persistLid split between
    // main and metrics streams is moot). A tick advances it in memory only: in
    // direct mode the store is localStorage (a write a second, for as long as
    // the tab is open). It must still count: after a gap the store is empty,
    // and on a quiet daemon a reconnect without any cursor would replay a short
    // tail instead of reporting what was missed.
    if (frame.id !== null) {
      if (frame.event === TICK_EVENT) state.tickId = frame.id;
      else {
        state.tickId = null;
        this.cursors.set(state.url, frame.id);
      }
    }
    let payload: Record<string, unknown> = {};
    try {
      const parsed = JSON.parse(frame.data);
      if (parsed && typeof parsed === "object" && "payload" in parsed) {
        payload = (parsed as { payload: Record<string, unknown> }).payload ?? {};
      }
    } catch {
      return; // malformed frame
    }
    this.sink.event(this.envelope(state, frame, payload));
    if (TRACKED_TYPES.has(frame.event)) {
      this.reduce(state, frame.event, payload);
      this.sink.status(this.snapshot(state));
    }
  }

  private envelope(
    state: DaemonState,
    frame: SseFrame,
    payload: Record<string, unknown>,
  ): EventEnvelope {
    return {
      daemonUrl: state.url,
      type: frame.event,
      payload,
      id: frame.id,
      at: state.lastEventAt ?? Date.now(),
    };
  }

  private reduce(
    state: DaemonState,
    kind: string,
    inner: Record<string, unknown>,
  ) {
    switch (kind) {
      case "index.start": {
        const run = (inner.run as string) ?? "";
        if (run) state.runs.add(run);
        break;
      }
      case "index.file": {
        // Count one in-flight item per `index.file`, balanced by
        // `artifact.indexed`. `index.embedding` is a sub-phase of an
        // already-counted `index.file`; counting it too over-reports.
        state.inFlight += 1;
        break;
      }
      case "artifact.indexed": {
        state.inFlight = Math.max(0, state.inFlight - 1);
        break;
      }
      case "index.complete": {
        const run = (inner.run as string) ?? "";
        if (run) state.runs.delete(run);
        if (state.runs.size === 0) state.inFlight = 0;
        break;
      }
      case "error": {
        state.openErrors += 1;
        break;
      }
      case "error.dismissed":
      case "error.fixed": {
        state.openErrors = Math.max(0, state.openErrors - 1);
        break;
      }
      case "comments.updated": {
        const aid = (inner.artifact_id as string) ?? "";
        const open = (inner.open_count as number) ?? 0;
        if (aid) {
          if (open > 0) {
            state.openCommentsByArtifact.set(aid, open);
          } else {
            state.openCommentsByArtifact.delete(aid);
          }
        }
        break;
      }
    }
  }

  private snapshot(state: DaemonState): DaemonSnapshot {
    let openComments = 0;
    for (const n of state.openCommentsByArtifact.values()) openComments += n;
    return {
      url: state.url,
      connected: state.connected,
      lastEventAt: state.lastEventAt,
      inFlight: state.inFlight,
      openErrors: state.openErrors,
      openComments,
      activeRuns: state.runs.size,
      authSuspect: state.authSuspect,
    };
  }
}

/// Synthetic frames (lag/gap) carry a bare JSON body, not the daemon
/// envelope. Tolerate anything.
function parseLoose(raw: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === "object") {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // fallthrough
  }
  return { raw };
}
