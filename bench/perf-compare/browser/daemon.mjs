// The mock daemon of one session: it serves one built SPA bundle, the few API answers the
// terminal pages read, and one real WebSocket per open terminal. Everything a page receives is
// counted here. A path it does not know is a 404 for both bundles alike, and is listed in the
// raw results.
import { randomBytes } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { fixtureCard } from "../../../tests/e2e/fixtures/fake-tap.mjs";
import { Capture, LiveTail } from "./conversation.mjs";
import { PROMPT_BOX, Terminal, Viewer } from "./terminals.mjs";
import { ServerSocket, refuseUpgrade } from "./websocket.mjs";

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".json": "application/json",
  ".webmanifest": "application/manifest+json",
};
const TICKET_TTL_MS = 30_000;
const PROJECT_DIR = "/work/example";
const HARNESSES = ["omp", "claude", "codex"];

/** Files are read once per run: a disk read is not part of what is compared. */
const files = new Map();
function readStatic(dist, path) {
  const file = join(dist, normalize(join("/", decodeURIComponent(path))));
  if (!files.has(file)) {
    let body = null;
    try {
      if (statSync(file).isFile()) body = readFileSync(file);
    } catch {
      // Not in the bundle: the SPA's own route, answered with its shell.
    }
    files.set(file, body);
  }
  return { file, body: files.get(file) };
}

const diff = (now, then) => Object.fromEntries(Object.keys(now).map((k) => [k, now[k] - then[k]]));

export class MockDaemon {
  /**
   * `lines`: the history of each terminal. `terminals`: how many there are, `t1` and on. `turns` and `tailHeld` add a terminal
   * `c1` with a captured conversation (and a live tail behind it, which makes its session a
   * working one). `park: false` is a tap that cannot park a viewer.
   */
  constructor({ dist, lines, terminals = 3, park = true, turns = 0, tailHeld = 0 }) {
    this.dist = dist;
    this.park = park;
    this.net = { requests: 0, httpBytes: 0, wsBytes: 0, tailBytes: 0, tailPolls: 0, sockets: 0, tickets: 0, takes: 0 };
    this.unknown = {};
    this.openSockets = 0;
    this.inFlight = 0;
    this.lastActivity = performance.now();
    this.tickets = new Map();
    this.connections = new Set();
    this.startedUnix = Math.floor(Date.now() / 1000);
    this.terminals = new Map();
    for (let n = 1; n <= terminals; n += 1) {
      const id = `t${n}`;
      const harness = HARNESSES[(n - 1) % HARNESSES.length];
      this.terminals.set(id, new Terminal(id, { harness, sid: `session-${id}`, lines }));
    }
    this.capture = null;
    this.live = null;
    if (turns > 0) {
      const c1 = new Terminal("c1", { harness: "claude", sid: "session-c1", lines, tailText: PROMPT_BOX });
      this.terminals.set("c1", c1);
      this.capture = new Capture(c1.sid, turns);
      if (tailHeld > 0) this.live = new LiveTail(c1.sid, tailHeld);
    }
    this.server = createServer((req, res) => void this.request(req, res));
    // Longer than any pause of a scenario: a reused connection must not cost a new handshake by accident.
    this.server.keepAliveTimeout = 120_000;
    this.server.on("upgrade", (req, raw, head) => this.upgrade(req, raw, head));
    this.server.on("connection", (s) => {
      this.connections.add(s);
      s.on("close", () => this.connections.delete(s));
    });
  }

  async listen() {
    await new Promise((resolve, reject) => {
      this.server.once("error", reject);
      this.server.listen(0, "127.0.0.1", resolve);
    });
    this.port = this.server.address().port;
    return this;
  }

  async close() {
    const closed = new Promise((resolve) => this.server.close(() => resolve()));
    for (const s of this.connections) s.destroy();
    await closed;
  }

  // ---------------------------------------------------------------- counters

  mark() {
    return { ...this.net };
  }
  since(mark) {
    return diff(this.net, mark);
  }

  /** Resolves once no request was open, and none arrived, for `ms`. The event stream does not count. */
  async quiet(ms, timeoutMs = 30_000) {
    const from = performance.now();
    while (this.inFlight > 0 || performance.now() - this.lastActivity < ms) {
      if (performance.now() - from > timeoutMs) throw new Error(`the page did not stop asking within ${timeoutMs} ms`);
      await new Promise((r) => setTimeout(r, 20));
    }
  }

  // ---------------------------------------------------------------- HTTP

  async request(req, res) {
    const url = new URL(req.url, "http://localhost");
    if (url.pathname === "/api/events") {
      this.net.requests += 1;
      // Open and silent: an idle daemon. A 404 here would keep the page reconnecting.
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
      res.write(": open\n\n");
      return;
    }
    this.net.requests += 1;
    this.inFlight += 1;
    this.lastActivity = performance.now();
    res.on("close", () => {
      this.inFlight -= 1;
      this.lastActivity = performance.now();
    });
    if (!url.pathname.startsWith("/api/")) {
      this.asset(url.pathname, res);
      return;
    }
    const parts = [];
    try {
      for await (const chunk of req) parts.push(chunk);
    } catch {
      return; // the page went away while it was asking
    }
    let body = {};
    try {
      body = JSON.parse(Buffer.concat(parts).toString("utf8") || "{}");
    } catch {
      // Not JSON: no answer below reads such a body.
    }
    this.api(req.method, url, body, res);
  }

  asset(path, res) {
    let { file, body } = readStatic(this.dist, path);
    if (body === null) ({ file, body } = readStatic(this.dist, "/index.html"));
    if (body === null) {
      res.writeHead(500).end(`no index.html in the bundle at ${this.dist}`);
      return;
    }
    res.writeHead(200, {
      "content-type": TYPES[extname(file)] ?? "application/octet-stream",
      "cache-control": path.startsWith("/assets/") ? "public, max-age=31536000, immutable" : "no-cache",
    });
    this.net.httpBytes += body.length;
    res.end(body);
  }

  json(res, value, status = 200) {
    const body = Buffer.from(JSON.stringify(value), "utf8");
    this.net.httpBytes += body.length;
    res.writeHead(status, {
      "content-type": status >= 400 ? "application/problem+json" : "application/json",
      "content-length": body.length,
      "cache-control": "no-store",
    });
    res.end(body);
    return body.length;
  }

  notFound(res, type) {
    this.json(res, { type: `urn:kb:errors:${type}`, title: "Not Found", status: 404, detail: "not in the mock" }, 404);
  }

  api(method, url, body, res) {
    const path = url.pathname;
    if (path === "/api/identity") {
      return this.json(res, { name: "perf", version: "0.0.0", host: "perf", kbs: ["notes"], terminal_admitted: true, warnings: [] });
    }
    if (path === "/api/kbs") return this.json(res, [{ name: "notes", count: 3 }]);
    if (path === "/api/sessions/live-status") return this.json(res, { sessions: [...this.terminals.values()].map((t) => this.liveRow(t)) });
    if (path === "/api/terms" && method === "GET") {
      const terms = [...this.terminals.values()].map((t) => this.termRow(t));
      return this.json(res, { terms, max_terms: 32, live_count: terms.length });
    }
    const term = /^\/api\/terms\/([^/]+)\/(.+)$/.exec(path);
    if (term) return this.termApi(method, this.terminals.get(term[1]), term[2], url, body, res);
    const session = /^\/api\/sessions\/([^/]+)(?:\/(.+))?$/.exec(path);
    if (session) return this.sessionApi(decodeURIComponent(session[1]), session[2] ?? "", url, res);
    return this.miss(method, path, res);
  }

  miss(method, path, res) {
    const key = `${method} ${path}`;
    this.unknown[key] = (this.unknown[key] ?? 0) + 1;
    this.notFound(res, "not-found");
  }

  termApi(method, term, op, url, body, res) {
    if (!term) return this.notFound(res, "terminal-not-found");
    if (op === "ticket" && method === "POST") {
      const ticket = randomBytes(16).toString("hex");
      this.tickets.set(ticket, { id: term.id, at: performance.now() });
      this.net.tickets += 1;
      return this.json(res, { ticket, expires_in: TICKET_TTL_MS / 1000, term: term.id });
    }
    if (op === "take-size" && method === "POST") {
      this.net.takes += 1;
      return this.json(res, term.take(Number(body.cols) || term.cols, Number(body.rows) || term.rows));
    }
    if (op === "release-size" && method === "POST") {
      term.owner = null;
      return this.json(res, {});
    }
    if (op === "read" && method === "GET") return this.json(res, { text: `${term.marker}\n`, truncated: false });
    if (op === "conversation/tail" && method === "GET" && this.live !== null && term.sid === this.live.sid) {
      this.net.tailPolls += 1;
      this.net.tailBytes += this.json(res, this.live.tail(url.searchParams));
      return;
    }
    return this.miss(method, url.pathname, res);
  }

  sessionApi(sid, op, url, res) {
    const term = [...this.terminals.values()].find((t) => t.sid === sid);
    if (term && op === "card") {
      const card = fixtureCard();
      card.session_id = sid;
      card.summary.display_name = `Terminal ${term.id}`;
      card.summary.harness = term.harness;
      card.summary.project_slug = "example";
      Object.assign(card.terminal, { term_id: term.id, harness: term.harness });
      return this.json(res, card);
    }
    if (this.capture !== null && sid === this.capture.sid) {
      if (op === "") return this.json(res, { session_id: sid, kb: "sessions", source_relative: "sessions/synthetic.html" });
      if (op === "view") return this.json(res, this.capture.view(url.searchParams));
    }
    return this.miss("GET", url.pathname, res);
  }

  termRow(t) {
    return {
      id: t.id,
      harness: t.harness,
      cwd: PROJECT_DIR,
      started_unix: this.startedUnix - 3600,
      resume_sid: null,
      pane_pid: 1,
      cols: t.cols,
      rows: t.rows,
      bracket_paste_flag: false,
      pane_dead: false,
      exit_code: null,
      grid_owner: t.owner,
      conf_version: 2,
      anchor_pid: 2,
      stale: false,
      session_id: t.sid,
      state: this.working(t) ? "working" : "waiting",
      blocked: false,
    };
  }

  /** Only the session with a live tail works: a moving state mark would add style work to every other scenario. */
  working(t) {
    return this.live !== null && t.sid === this.live.sid;
  }

  liveRow(t) {
    const working = this.working(t);
    const since = this.startedUnix - 300;
    return {
      session_id: t.sid,
      harness: t.harness,
      holder: working ? "agent" : "human",
      state: working ? "working" : "waiting",
      source: "hook",
      confidence: "observed",
      since_unix: since,
      since_secs: Math.floor(Date.now() / 1000) - since,
      resume: "",
      blocked: false,
      project: "example",
      cwd: PROJECT_DIR,
      term: t.id,
      name: `Terminal ${t.id}`,
      name_source: "native",
      status: { model: "model", context_pct: 40, branch: "main" },
    };
  }

  // ---------------------------------------------------------------- WebSocket

  upgrade(req, raw, head) {
    raw.on("error", () => raw.destroy());
    const url = new URL(req.url, "http://localhost");
    const term = this.terminals.get(/^\/api\/terms\/([^/]+)\/ws$/.exec(url.pathname)?.[1] ?? "");
    const ticket = this.tickets.get(url.searchParams.get("ticket") ?? "");
    // A ticket is for one terminal and one use, as on the daemon.
    this.tickets.delete(url.searchParams.get("ticket") ?? "");
    if (!term || ticket?.id !== term.id || performance.now() - ticket.at > TICKET_TTL_MS) {
      refuseUpgrade(raw, 403, "Forbidden");
      return;
    }
    this.net.sockets += 1;
    this.openSockets += 1;
    let viewer = null;
    const socket = new ServerSocket(req, raw, head, {
      onText: (text) => viewer?.onText(text),
      onSent: (bytes) => {
        this.net.wsBytes += bytes;
      },
      onClose: () => {
        this.openSockets -= 1;
        viewer?.leave();
      },
    });
    viewer = new Viewer(term, socket, { park: this.park });
    const number = (name) => Number(url.searchParams.get(name) ?? 0);
    const history = url.searchParams.has("history") ? number("history") : null;
    void viewer.join({ from: number("from"), epoch: url.searchParams.get("epoch"), mseq: number("mseq"), history });
  }
}
