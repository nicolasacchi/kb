// T14 — fake kb-term tap for the SPA e2e tests.
//
// `installFakeTerminal(page, opts)` wires `page.route` for the card,
// the terms list and the ticket endpoint, and
// `page.routeWebSocket('**/api/terms/*/ws*', ...)` for the stream,
// serving the numbered-line generator (`L000001..LNNNNNN`) with the
// 8-byte big-endian offset framing from the phone spike
// (`spikes/kb-term/phone/server.mjs`). All content is synthetic.
//
// Served wire shape (what the browser sees after kb-server strips the
// viewer-id prefix): binary frames = 8-byte BE u64 offset + payload;
// text frames = `{"t": ...}` JSON. Join sends `hello`, `profile`,
// `seed{offset:X,len}` (X = stream position = len) and the seed payload
// in chunks all at offset X, with live bytes continuing at X;
// resume sends `hello` only and replays from `?from=` (minus the
// optional rewind overlap). The fake records ticket requests, socket
// URLs/`from` values, client input frames and close codes for
// assertions.

export const TERM_ID = "t-e2e";
export const SID = "spec-t14-terminal";

/** Bytes `seedLines` counts per line: one less than a line has, so a seed usually ends inside one. */
const LINE_LEN = 8;
const LINE_BYTES = 9; // "L000001\r\n"

function numberedStream(total) {
  const lines = [];
  for (let i = 1; i <= total; i += 1) {
    lines.push(`L${String(i).padStart(6, "0")}\r\n`);
  }
  return Buffer.from(lines.join(""), "utf8");
}

// Terminal queries the guards must swallow (DA1, DA2, XTVERSION, DSR,
// XTWINOPS, kitty keyboard, DCS +q/$q, OSC 11/52 queries).
const QUERY_BYTES = Buffer.from(
  "\u001b[c\u001b[>c\u001b[>q\u001b[5n\u001b[6n\u001b[?996n\u001b[?2026$p\u001b[16t\u001b[?u\u001bP+q\u001b\\\u001bP$q\u001b\\\u001b]11;?\u001b\\\u001b]52;c;?\u001b\\",
  "utf8",
);

export function profileFrame(patch) {
  return JSON.stringify({
    t: "profile",
    xterm: "6.0.0",
    serialize: "0.14.0",
    width: "unicode-graphemes@0.4.0",
    image: "0.9.0",
    cols: 120,
    rows: 40,
    scrollback: 50000,
    scroll_on_erase_in_display: true,
    cell_px_w: 9,
    cell_px_h: 18,
    theme: null,
    ...(patch ?? {}),
  });
}

/** What the server answers for an uploaded file; the kind follows the name. */
export function fileAnswer(name, bytes) {
  const kind = /\.(png|jpe?g|gif|webp)$/i.test(name) ? "image" : /\.pdf$/i.test(name) ? "pdf" : /\.(txt|md|log)$/i.test(name) ? "text" : "opaque";
  return {
    path: `/run/kb-term/s/synthetic/up/${name}`,
    name,
    bytes,
    kind,
    sha256: "ab".repeat(32),
    mime: null,
    kb: { status: "skipped", reason: "not-configured", id: null, stub_rel: null, created: null, inlined: null },
  };
}

export function helloFrame(epoch, viewer, harness) {
  return JSON.stringify({
    t: "hello",
    proto: "kb-term/1",
    session: "s1",
    epoch: epoch ?? "E1",
    harness: harness ?? "omp",
    bound_sid: SID,
    // T18: the viewer id the tap names for this socket (older taps omit it).
    ...(viewer ? { viewer } : {}),
  });
}

export function binary(offset, payload) {
  const out = Buffer.alloc(8 + payload.length);
  out.writeBigUInt64BE(BigInt(offset), 0);
  payload.copy(out, 8);
  return out;
}

const OFF_LANE = {
  available: false,
  reason: "fixture",
  files: [],
  total: 0,
  decisions: [],
  commits: [],
  kind_counts: {},
  items: [],
  open_count: 0,
  raised_count: 0,
  open: [],
  raised: [],
  read: 0,
  edited: 0,
  wrote: 0,
};

export function fixtureCard() {
  return {
    schema: "kb-session-card/1",
    session_id: SID,
    kb: "mem",
    artifact_id: "a1",
    text: "",
    summary: {
      available: true,
      display_name: "Synthetic T14 session",
      harness: "omp",
      active_secs: 10,
      started_at: 1760000000,
      ended_at: 1760000010,
      segment_chain: [],
      child_total: 0,
      resume: "",
    },
    outcome: { available: false, reason: "fixture", verdict: "unknown", checks: [], not_committed: null },
    files: { ...OFF_LANE, files: [] },
    decisions: { ...OFF_LANE, decisions: [] },
    commits: { ...OFF_LANE, commits: [] },
    research: { ...OFF_LANE, items: [], kind_counts: {} },
    comments: { ...OFF_LANE, open: [], raised: [] },
    readings: { ...OFF_LANE, items: [] },
    memory: { ...OFF_LANE, items: [] },
    live: { available: true, state: "working", holder: "omp", idle_secs: 0 },
    slate: { available: false, reason: "fixture", items: [], total: 0 },
    children: { available: false, reason: "fixture", total: 0, items: [], next_after: null },
    terminal: {
      available: true,
      term_id: TERM_ID,
      harness: "omp",
      state: "working",
      admitted: true,
    },
  };
}

/**
 * The page's event stream (`/api/events`), answered in the page itself so that a test can push one frame
 * into the OPEN stream: `page.route` can only answer a whole response, which ends the stream. Direct
 * transport, because the shared worker's own fetch is out of a page's reach.
 */
async function fakeEvents(page) {
  await page.addInitScript(() => {
    localStorage.setItem("kb:sse:transport", "direct");
    const text = new TextEncoder();
    const open = new Set();
    // Pushed before the app opened its stream: the first frames it reads.
    let early = "";
    window.__kbPushEvent = (frame) => {
      if (open.size === 0) early += frame;
      for (const c of open) c.enqueue(text.encode(frame));
    };
    const real = window.fetch;
    window.fetch = (input, init) => {
      const url = new URL(input instanceof Request ? input.url : String(input), location.href);
      if (url.pathname !== "/api/events") return real.call(window, input, init);
      let mine;
      const body = new ReadableStream({
        start(c) {
          mine = c;
          open.add(c);
          c.enqueue(text.encode(`: open\n\n${early}`));
          early = "";
        },
        cancel: () => void open.delete(mine),
      });
      init?.signal?.addEventListener("abort", () => {
        if (open.delete(mine)) mine.error(new DOMException("aborted", "AbortError"));
      });
      return Promise.resolve(new Response(body, { headers: { "content-type": "text/event-stream" } }));
    };
  });
}

/**
 * Labels, pins and program titles as the runner keeps them, with the daemon's `PATCH /api/terms/{id}` and
 * its `term.state` event in front: ONE store for every page of a test, whichever browser context it is in.
 * Pass it to each page's install (`installFakeTerminal(page, { meta })`):
 *   - `fields(id)`: the three list fields of a row (none with `old: true`, a runner that predates them).
 *     The fake's own row has them already; a spec that answers the list itself spreads them into its rows;
 *   - `set(id, patch)`: change them on the host. No event: a page knows at its next list read;
 *   - `changed(id)`: the `term.state` event, to every page: they read the list again;
 *   - `patches`: every PATCH received, `{ id, body }`, refused ones included;
 *   - `refuse(status | null)`: answer PATCH with this status (nothing is kept) until called with null;
 *   - `hold()`: keep PATCH answers back until the returned function is called.
 */
export function fakeTermMeta(opts = {}) {
  const kept = new Map();
  const pages = new Set();
  const patches = [];
  let refused = opts.old ? 409 : null;
  let gate = Promise.resolve();
  const of = (id) => kept.get(id) ?? { label: null, pinned: false, title: null };
  const set = (id, patch) => void kept.set(id, { ...of(id), ...patch });
  const changed = async (id) => {
    const frame = `event: term.state\ndata: ${JSON.stringify({ v: 1, payload: { id, state: "live" } })}\n\n`;
    await Promise.all(
      // A page that is loading a document has nobody to tell: it reads the list when it is there.
      [...pages].map((page) => page.evaluate((f) => window.__kbPushEvent?.(f), frame).catch(() => undefined)),
    );
  };
  const problem = (status, type, title, detail) => ({
    status,
    contentType: "application/problem+json",
    body: JSON.stringify({ type: `urn:kb:errors:${type}`, title, detail }),
  });
  const install = async (page) => {
    pages.add(page);
    page.once("close", () => pages.delete(page));
    await fakeEvents(page);
    await page.route(/\/api\/terms\/[^/?]+$/, async (route) => {
      const req = route.request();
      if (req.method() !== "PATCH") return route.fallback();
      const id = new URL(req.url()).pathname.split("/").pop();
      const body = req.postDataJSON();
      patches.push({ id, body });
      await gate;
      if (req.headers()["x-kb-intent"] !== "terminal") {
        return route.fulfill(problem(403, "terminal-intent-required", "Forbidden", "intent required"));
      }
      if (refused === 409) return route.fulfill(problem(409, "terminal-runner-too-old", "Conflict", "update kb-termd"));
      if (refused !== null) {
        return route.fulfill(problem(refused, "terminal-bad-reply", "Bad Gateway", "the terminal runner gave no answer"));
      }
      const patch = {};
      if ("label" in body) patch.label = [...(body.label ?? "").trim()].slice(0, 40).join("").trim() || null;
      if ("pinned" in body) patch.pinned = body.pinned;
      set(id, patch);
      // As the daemon does it: the event goes out before the answer.
      await changed(id);
      const { label, pinned } = of(id);
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ label, pinned }) });
    });
  };
  return {
    patches,
    fields: (id) => (opts.old ? {} : of(id)),
    set,
    changed,
    refuse: (status) => {
      refused = status;
    },
    hold: () => {
      let release;
      gate = new Promise((resolve) => {
        release = resolve;
      });
      return release;
    },
    install,
  };
}

/**
 * Install the fake terminal. Returns a stats object:
 * `{ tickets, ticketRequests, sockets, froms, inputs, closes }`, plus the
 * T17 controls (all additive, inert unless used):
 *   - `dropNow(code = 1001)`: close every open socket from the relay side.
 *   - `refuse(status | null)`: answer ticket requests with `status` (e.g.
 *     503, a retryable failure) until called with null; every request is
 *     still counted in `tickets`.
 *   - `holdAt` option + `release()`: the stream pauses at that absolute
 *     byte offset until released, so a test can act while it is "live".
 *   - `shortHistory` option: a full join answers the `history` of its URL
 *     like a current tap, with that many lines and `partial: true` when the
 *     seed holds more. Without it the fake is an older tap: always the whole
 *     seed. `stats.histories` lists what each socket asked for.
 *
 * T18 (all additive, inert unless `opts.drive` is true): the phone Drive
 * controls. `drive: true` also fakes `POST /api/terms/*\/{paste,enter,keys,
 * take-size,release-size,upload}` and `GET /api/sessions/live-status`, recording every
 * Drive request in `stats.drive` (`{op, headers, json, bytes, contentType}`).
 * Options: `fileDelete` (the list says a file sent into the terminal can be deleted), `harness` (term row, card, hello), `project` (the card's
 * `summary.project_slug`; absent = a session without a project), `bracketPaste` (the row's
 * `bracket_paste_flag`), `gridOwner` (the row's `grid_owner`; the default is `"local:1"`, a local
 * attach: the fake's stream is a fixed 120x40 one, and the desktop panel fits a grid the web owns
 * or nobody does to its window when the terminal is opened, with a `take-size` this fake could only
 * leak to the daemon; it never takes from a local attach. A spec about that fit passes `null`, a
 * free grid, with `drive` and `followTakes`), `followTakes` (with `drive`: an accepted `take-size`
 * really moves the grid, as the runner's does: the row lists the new size and owner, every open
 * socket gets a `resize`, a later socket's profile carries it; `release-size` frees the owner.
 * Without it the fake answers the take and keeps its 120x40 grid), `viewer` (the
 * id the hello names). Controls: `replyDrive(op, status, body)` queues the
 * answer for the next request of that op; `setBlocked(on, tool?, request?)` flips the
 * live-status row's `blocked` (the SPA picks it up on its next poll); `prompt` is what the
 * daemon's read of the screen finds while it is (`{lines, token}`, or null for none).
 *
 * The terminals list (additive, inert unless used): `listReads` counts the list reads answered so far;
 * `listRow(patch)` lays `patch` over the listed row from the next read on (what the list SAYS, e.g.
 * another `grid_owner` or `stale: true`; the grid and the stream do not change), `listRow(null)` ends it.
 *
 * `meta` option (a `fakeTermMeta()`): the runner that keeps labels, pins and program titles. Without it the
 * row has none of the three fields, as from an older runner, and the app keeps labels in the browser.
 */
export async function installFakeTerminal(page, opts = {}) {
  const total = opts.total ?? 2000;
  const seedLines = opts.seedLines ?? Math.min(total, 500);
  const pace = opts.pace ?? 1;
  const rewind = opts.rewind ?? 0;
  const gapAt = opts.gapAt ?? null;
  const exitCode = opts.exitCode ?? null;
  const ticketStatus = opts.ticketStatus ?? null;
  const profilePatch = opts.profilePatch ?? null;
  const secondProfile = opts.secondProfile ?? null;
  const midResize = opts.midResize ?? null;
  let midResizeSent = false;
  const seedByteLen = LINE_LEN * seedLines;
  // The numbered-line stream, optionally with reply-guard queries
  // spliced in right after the seed region. The query bytes are real
  // pane-output bytes occupying real stream offsets (they would have
  // lived on the wire between the seed and the rest of the lines).
  let stream = numberedStream(total);
  if (opts.injectQueries) {
    stream = Buffer.concat([
      stream.subarray(0, seedByteLen),
      QUERY_BYTES,
      stream.subarray(seedByteLen),
    ]);
  }
  if (opts.widthTest) {
    // 40 kitty placeholder cells (U+10EEEE + combining acute) on line 1.
    const cells = Buffer.from("\u{10EEEE}\u0301".repeat(40), "utf8");
    stream = Buffer.concat([cells, Buffer.from("\r\n", "utf8"), stream]);
  }

  // FUPHONELINKS (additive, inert unless set): synthetic text appended after the numbered
  // lines, so a spec can put a link on screen without touching any stream offset.
  if (opts.tailText) stream = Buffer.concat([stream, Buffer.from(String(opts.tailText), "utf8")]);

  let holdAt = opts.holdAt ?? null;
  let refuseStatus = null;
  const liveSockets = new Set();
  const harness = opts.harness ?? "omp";
  const driveReplies = {};
  const live = { blocked: false, tool: null, request: null, since: 0 };
  // The grid as the runner would report it; it moves only with `followTakes`.
  const grid = { cols: 120, rows: 40, owner: opts.gridOwner === undefined ? "local:1" : opts.gridOwner };
  let resizeSeq = 1;
  let listPatch = null;
  const stats = {
    listReads: 0,
    listRow: (patch) => {
      listPatch = patch;
    },
    drive: [],
    prompt: { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"], token: "e2e0000000000001" },
    replyDrive: (op, status, body) => {
      (driveReplies[op] ??= []).push({ status, body: body ?? {} });
    },
    setBlocked: (on, tool, request) => {
      live.blocked = on;
      live.tool = tool ?? null;
      live.request = request ?? null;
      live.since = Math.floor(Date.now() / 1000);
    },
    tickets: 0,
    ticketRequests: [],
    sockets: 0,
    froms: [],
    histories: [],
    inputs: [],
    closes: [],
    dropNow: (code = 1001) => {
      for (const entry of [...liveSockets]) entry.drop(code);
    },
    refuse: (status) => {
      refuseStatus = status;
    },
    release: () => {
      holdAt = null;
    },
    /** Another client sets the grid: the row, every open socket and (with `followTakes`) every later one have it. */
    resizeGrid: (cols, rows, owner = grid.owner) => {
      grid.cols = cols;
      grid.rows = rows;
      grid.owner = owner;
      resizeSeq += 1;
      for (const entry of [...liveSockets]) entry.resize(resizeSeq, cols, rows);
    },
  };
  let dropsLeft = opts.drops ?? 0;
  let restartDone = false;
  let gapDone = false;
  // Once per install (not per socket): the full rejoin after the grid
  // change must not receive the second Profile again.
  let secondProfileSent = false;
  const dropEvery = opts.dropEvery ?? null;

  const card = fixtureCard();
  card.summary.harness = harness;
  card.terminal.harness = harness;
  // TERMUI: the rail reads a captured session's project off its card (`summary.project_slug`, the
  // session row's own slug) and loads the detail only when the card cannot name one. A spec whose
  // mocked detail names a project passes the same slug here, as one real session row would.
  if (opts.project) card.summary.project_slug = opts.project;
  if (opts.meta) await opts.meta.install(page);
  // BSHELL: the terminal page (/term/:id) gates on the identity's terminal
  // admission, which the card lane alone no longer stands in for.
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = await res.json();
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
  await page.route("**/api/sessions/*/card", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify(card),
    }),
  );
  await page.route("**/api/terms", (route) => {
    if (route.request().method() === "GET") {
      stats.listReads += 1;
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          ...(opts.fileDelete ? { file_delete: true } : {}),
          terms: [
            {
              id: TERM_ID,
              harness,
              cwd: "/synthetic",
              started_unix: 1760000000,
              resume_sid: null,
              pane_pid: 1,
              cols: grid.cols,
              rows: grid.rows,
              bracket_paste_flag: opts.bracketPaste ?? false,
              pane_dead: false,
              exit_code: null,
              grid_owner: grid.owner,
              conf_version: 1,
              anchor_pid: null,
              stale: false,
              session_id: SID,
              state: "working",
              blocked: false,
              ...opts.meta?.fields(TERM_ID),
              ...listPatch,
            },
          ],
        }),
      });
    }
    return route.continue();
  });
  // BPH-S3: the app-wide notifier reads the pause policy's memory view once per page. The daemon under
  // test has no terminal tier (this file fakes it), so it is faked too: calm, nothing to pause.
  await page.route("**/api/terms/memory", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        mode: "off",
        state: "calm",
        brake: false,
        nothing_idle: false,
        psi_full_avg10: 0,
        swap_pct: 0,
        mem_available_bytes: 34359738368,
        mem_total_bytes: 68719476736,
        sessions: 1,
        candidates: [],
        last_acts: [],
        would_pause_7d: 0,
      }),
    });
  });
  // The hub reads the queue of heavy jobs: nobody in it, so nothing is drawn.
  await page.route("**/api/terms/turns", (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ turns: [] }) }),
  );
  // The header of a terminal reads the limits of its plan: faked as switched off, so nothing is drawn.
  await page.route("**/api/usage-limits", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ checked_at: null, reason: "off", plans: [] }),
    }),
  );
  await page.route("**/api/terms/*/ticket", (route) => {
    stats.tickets += 1;
    stats.ticketRequests.push({
      method: route.request().method(),
      headers: route.request().headers(),
    });
    if (refuseStatus !== null) {
      return route.fulfill({ status: refuseStatus, body: "" });
    }
    if (ticketStatus !== null) {
      return route.fulfill({ status: ticketStatus, body: "" });
    }
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ ticket: "a".repeat(32), expires_in: 30, term: TERM_ID }),
    });
  });

  if (opts.drive) {
    await page.route(/\/api\/terms\/[^/]+\/(paste|enter|keys|take-size|release-size|upload|files)(\?.*)?$/, async (route) => {
      const req = route.request();
      const at = new URL(req.url());
      const op = at.pathname.split("/").pop();
      const isFile = op === "upload" || op === "files";
      const raw = req.postDataBuffer();
      const contentType = req.headers()["content-type"] ?? "";
      let json = null;
      if (!isFile && raw !== null) {
        try {
          json = JSON.parse(raw.toString("utf8"));
        } catch {
          json = null;
        }
      }
      stats.drive.push({ op, headers: req.headers(), json, bytes: isFile ? (raw?.length ?? 0) : null, contentType, name: at.searchParams.get("name"), keep: at.searchParams.get("keep") });
      const queued = driveReplies[op]?.shift();
      if (queued) {
        return route.fulfill({
          status: queued.status,
          contentType: queued.status >= 400 ? "application/problem+json" : "application/json",
          body: JSON.stringify(queued.body),
        });
      }
      const ok =
        op === "upload"
          ? { path: "/run/kb-term/s/synthetic/up/" + "ab".repeat(32) + ".png", bytes: raw?.length ?? 0, mime: "image/png", sha256: "ab".repeat(32) }
          : op === "files"
            ? fileAnswer(at.searchParams.get("name") ?? "file", raw?.length ?? 0)
            : op === "take-size"
            ? { cols: json?.cols ?? 0, rows: json?.rows ?? 0, owner: "kb-term" }
            : {};
      if (opts.followTakes && op === "take-size" && json?.cols > 0 && json?.rows > 0) {
        grid.cols = json.cols;
        grid.rows = json.rows;
        grid.owner = "kb-term";
        resizeSeq += 1;
        for (const entry of [...liveSockets]) entry.resize(resizeSeq, grid.cols, grid.rows);
      }
      if (opts.followTakes && op === "release-size") grid.owner = null;
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(ok) });
    });
    await page.route("**/api/terms/*/read", (route) =>
      route.fulfill({ json: { text: stats.prompt?.lines.join("\n") ?? "", truncated: false, prompt: live.blocked ? stats.prompt : null } }),
    );
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              session_id: SID,
              harness,
              holder: "agent",
              state: "working",
              source: "hook",
              confidence: "observed",
              since_unix: 1760000000,
              since_secs: 10,
              resume: "",
              blocked: live.blocked,
              ...(live.blocked ? { blocked_since_unix: live.since } : {}),
              ...(live.blocked && live.tool ? { blocked_tool: live.tool } : {}),
              ...(live.blocked && live.request ? { request: live.request } : {}),
              term: TERM_ID,
            },
          ],
        }),
      }),
    );
  }

  await page.routeWebSocket("**/api/terms/*/ws*", (ws) => {
    stats.sockets += 1;
    const url = new URL(ws.url());
    const fromParam = url.searchParams.get("from");
    const from = fromParam === null ? 0 : Number(fromParam);
    stats.froms.push(fromParam === null ? null : from);
    const history = url.searchParams.get("history");
    stats.histories.push(history === null ? null : Number(history));
    let closed = false;
    let cursor = 0;
    const entry = {
      drop: (code) => {
        if (closed) return;
        closed = true;
        ws.close({ code });
      },
      resize: (seq, cols, rows) => {
        if (!closed) ws.send(JSON.stringify({ t: "resize", seq, offset: cursor, cols, rows }));
      },
    };
    liveSockets.add(entry);
    ws.onMessage((msg) => {
      stats.inputs.push(String(msg.toString()));
    });
    // Playwright's onClose handler receives (code, reason) positionally.
    ws.onClose((code) => {
      stats.closes.push(code);
      closed = true;
      liveSockets.delete(entry);
    });
    const sendText = (t) => {
      if (!closed) ws.send(t);
    };
    const sendBinary = (off, payload) => {
      if (!closed) ws.send(binary(off, payload));
    };
    sendText(helloFrame(opts.epoch, opts.viewer, harness));
    // After the grid change every later socket announces the CURRENT
    // grid (a real tap would), else each rejoin would flip it back.
    sendText(
      profileFrame({
        ...(opts.followTakes ? { cols: grid.cols, rows: grid.rows } : {}),
        ...(secondProfileSent ? { ...(profilePatch ?? {}), ...secondProfile } : (profilePatch ?? {})),
      }),
    );
    const full = from === 0;
    if (full) {
      // Like the tap: the seed is captured at X = the stream position
      // (here the seed byte length) and every seed chunk carries X;
      // live bytes continue from exactly X.
      const X = Math.min(seedByteLen, stream.length);
      const cut = opts.shortHistory && history !== null ? Math.max(0, X - Number(history) * LINE_BYTES) : 0;
      const seed = stream.subarray(cut, X);
      sendText(JSON.stringify({ t: "seed", offset: X, len: seed.length, ...(cut > 0 ? { partial: true } : {}) }));
      for (let i = 0; i < seed.length; i += 4096) {
        sendBinary(X, seed.subarray(i, Math.min(seed.length, i + 4096)));
      }
      cursor = X;
    } else {
      cursor = Math.max(0, from - rewind);
    }
    const connStart = cursor;
    const pump = () => {
      if (closed) return;
      if (exitCode !== null && cursor >= stream.length) {
        sendText(JSON.stringify({ t: "exit", seq: 1, code: exitCode, offset: stream.length }));
        closed = true;
        setTimeout(() => ws.close({ code: 1000 }), 10);
        return;
      }
      if (gapAt !== null && !gapDone && cursor >= gapAt && cursor < stream.length) {
        gapDone = true;
        sendBinary(cursor + 100, Buffer.from("GAPGAPGAPG", "utf8"));
        setTimeout(() => pump(), pace);
        return;
      }
      if (
        secondProfile !== null &&
        !secondProfileSent &&
        cursor > seedByteLen
      ) {
        secondProfileSent = true;
        sendText(profileFrame(secondProfile));
        setTimeout(() => pump(), pace);
        return;
      }
      if (midResize !== null && !midResizeSent && cursor > seedByteLen) {
        midResizeSent = true;
        sendText(JSON.stringify({ t: "resize", seq: 2, offset: cursor, cols: midResize.cols, rows: midResize.rows }));
        setTimeout(() => pump(), pace);
        return;
      }
      if (opts.restartOnce && !restartDone && cursor > 0) {
        restartDone = true;
        closed = true;
        ws.close({ code: 1012 });
        return;
      }
      if (cursor >= stream.length) {
        // Idle open socket (browser keeps it; onclose settles liveness).
        setTimeout(() => pump(), 50);
        return;
      }
      if (dropsLeft > 0 && dropEvery !== null && cursor - connStart >= dropEvery) {
        dropsLeft -= 1;
        closed = true;
        ws.close({ code: 1001 });
        return;
      }
      if (holdAt !== null && cursor >= holdAt) {
        setTimeout(() => pump(), 20);
        return;
      }
      const end = Math.min(holdAt ?? stream.length, stream.length, cursor + 2048);
      sendBinary(cursor, stream.subarray(cursor, end));
      cursor = end;
      setTimeout(() => pump(), pace);
    };
    pump();
  });
  return stats;
}
