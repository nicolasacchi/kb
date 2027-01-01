// The harness's own check, without a browser: node --test bench/perf-compare/browser/selftest.mjs
// A mock that speaks the terminal protocol wrongly would measure how a page recovers from errors.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { LiveTail } from "./conversation.mjs";
import { MockDaemon } from "./daemon.mjs";
import { startLink } from "./link.mjs";
import { installProbe } from "./probe.mjs";
import { render, stat, verdict } from "./report.mjs";
import { GROUPS, conditions } from "./scenarios.mjs";
import { longestChain } from "./session.mjs";
import { decodeFrame, encodeFrame } from "./websocket.mjs";

const dist = mkdtempSync(join(tmpdir(), "kb-perf-selftest-"));
writeFileSync(join(dist, "index.html"), "<!doctype html><title>shell</title>");
after(() => rmSync(dist, { recursive: true, force: true }));

/** A terminal client: collects what arrives, as `{ offset, bytes }` for output and as JSON for the rest. */
class Client {
  static async open(origin, id, query = "", ticket = null) {
    const c = new Client();
    c.ticket = ticket ?? (await (await fetch(`${origin}/api/terms/${id}/ticket`, { method: "POST", body: "{}" })).json()).ticket;
    c.frames = [];
    c.waiting = [];
    c.ws = new WebSocket(`${origin.replace("http", "ws")}/api/terms/${id}/ws?ticket=${c.ticket}${query}`);
    c.ws.binaryType = "arraybuffer";
    c.ws.onmessage = ({ data }) => {
      if (typeof data === "string") c.frames.push(JSON.parse(data));
      else c.frames.push({ t: "output", offset: Number(Buffer.from(data).readBigUInt64BE(0)), bytes: Buffer.from(data).subarray(8) });
      for (const wake of c.waiting.splice(0)) wake();
    };
    c.closed = new Promise((resolve) => {
      c.ws.onclose = resolve;
    });
    await new Promise((resolve, reject) => {
      c.ws.onopen = resolve;
      c.ws.onerror = () => reject(new Error("refused"));
    });
    return c;
  }
  /** Waits until `test(frames)` holds, and takes the frames. */
  async take(test) {
    while (!test(this.frames)) await new Promise((r) => this.waiting.push(r));
    return this.frames.splice(0);
  }
  say(t) {
    this.ws.send(JSON.stringify({ t }));
  }
  async close() {
    this.ws.close(1000);
    await this.closed;
  }
}

const outputOf = (frames) => Buffer.concat(frames.filter((f) => f.t === "output").map((f) => f.bytes));
const size = (frames) => outputOf(frames).length;

async function withDaemon(options, body) {
  const daemon = await new MockDaemon({ dist, lines: 200, ...options }).listen();
  try {
    await body(daemon, `http://127.0.0.1:${daemon.port}`);
  } finally {
    await daemon.close();
  }
}

test("a frame of every length form survives masking and the trip", () => {
  for (const n of [0, 125, 126, 65535, 65536]) {
    const payload = Buffer.alloc(n, 0x5a);
    const plain = decodeFrame(encodeFrame(0x2, payload));
    assert.equal(plain.op, 0x2);
    assert.ok(plain.payload.equals(payload));
    const sent = encodeFrame(0x1, payload);
    const mask = Buffer.from([1, 2, 3, 4]);
    const at = sent.length - n;
    const masked = Buffer.concat([sent.subarray(0, at), mask, Buffer.from(payload.map((b, i) => b ^ mask[i & 3]))]);
    masked[1] |= 0x80;
    assert.equal(decodeFrame(masked.subarray(0, masked.length - 1)), null, "an incomplete frame is not a frame");
    assert.ok(decodeFrame(masked).payload.equals(payload));
  }
});

test("a full join gets hello, profile, the whole history, then live bytes from the seed's offset", () =>
  withDaemon({}, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    const total = t1.head;
    const c = await Client.open(origin, "t1");
    const joined = await c.take((f) => size(f) >= total);
    assert.deepEqual(joined.slice(0, 3).map((f) => f.t), ["hello", "profile", "seed"]);
    assert.equal(joined[0].bound_sid, "session-t1");
    assert.equal(joined[2].offset, total);
    assert.ok(outputOf(joined).equals(t1.bytes(0, total)));
    t1.print(1);
    const [live] = await c.take((f) => f.length > 0);
    assert.equal(live.offset, total);
    await assert.rejects(Client.open(origin, "t1", "", c.ticket), /refused/, "a ticket is good for one socket");
    await c.close();
    assert.equal(daemon.openSockets, 0);
  }));

test("a join that asks for a short history gets the newest lines, and hears whether there are more", () =>
  withDaemon({}, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    for (const [history, partial] of [[50, true], [2000, undefined]]) {
      const c = await Client.open(origin, "t1", `&history=${history}`);
      const [, , seed, ...rest] = await c.take((f) => f.some((x) => x.t === "seed") && size(f) >= f.find((x) => x.t === "seed").len);
      assert.deepEqual([seed.offset, seed.partial], [t1.head, partial]);
      const got = outputOf(rest);
      assert.ok(got.equals(t1.bytes(t1.head - got.length, t1.head)));
      assert.equal(got.length < t1.head, partial === true);
      await c.close();
    }
  }));

test("a resume gets only what was missed, with the grid change in its place", () =>
  withDaemon({}, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    const from = t1.head;
    t1.print(3);
    const grid = t1.head;
    t1.take(100, 30);
    t1.print(3);
    const c = await Client.open(origin, "t1", `&from=${from}&epoch=${t1.epoch}`);
    const frames = await c.take((f) => size(f) >= t1.head - from);
    assert.deepEqual(frames.map((f) => f.t), ["hello", "output", "resize", "output"]);
    assert.equal(frames[2].offset, grid);
    assert.ok(outputOf(frames).equals(t1.bytes(from, t1.head)));
    await c.close();
  }));

test("a parked viewer gets nothing; unpark brings what it missed, or the current screen after a lot", () =>
  withDaemon({}, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    const c = await Client.open(origin, "t1");
    await c.take((f) => size(f) >= t1.head);
    // The pong says that the park before it was read.
    const settle = async () => {
      c.say("ping");
      return c.take((f) => f.some((x) => x.t === "pong"));
    };
    c.say("park");
    await settle();
    const before = t1.head;
    t1.print(5);
    assert.deepEqual((await settle()).map((f) => f.t), ["pong"]);
    c.say("unpark");
    const missed = await c.take((f) => size(f) >= t1.head - before);
    assert.ok(outputOf(missed).equals(t1.bytes(before, t1.head)));

    c.say("park");
    await settle();
    t1.print(20_000);
    c.say("unpark");
    const [grid, seed] = await c.take((f) => f.some((x) => x.t === "seed") && size(f) >= f.find((x) => x.t === "seed").len);
    assert.deepEqual([grid.t, seed.t, seed.partial], ["resize", "seed", true]);
    assert.ok(seed.len < t1.head / 5);
    await c.close();
  }));

test("an older tap offers no park and ignores one", () =>
  withDaemon({ park: false }, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    const c = await Client.open(origin, "t1");
    const joined = await c.take((f) => size(f) >= t1.head);
    assert.equal(joined[0].park, undefined);
    c.say("park");
    c.say("ping");
    await c.take((f) => f.some((x) => x.t === "pong"));
    t1.print(1);
    await c.take((f) => f.some((x) => x.t === "output"));
    await c.close();
  }));

test("what is typed comes back as output, letters only", () =>
  withDaemon({}, async (daemon, origin) => {
    const t1 = daemon.terminals.get("t1");
    const c = await Client.open(origin, "t1");
    await c.take((f) => size(f) >= t1.head);
    const from = t1.head;
    c.ws.send(JSON.stringify({ t: "input", data: "q\u001b\r" }));
    const [echo] = await c.take((f) => f.length > 0);
    assert.deepEqual([echo.offset, echo.bytes.toString("utf8"), t1.head], [from, "q", from + 1]);
    await c.close();
  }));

test("requests side by side are one step, requests that follow each other are as many", () => {
  assert.equal(longestChain([]), 0);
  assert.equal(longestChain([{ from: 0, to: 10 }, { from: 1, to: 30 }, { from: 2, to: 20 }]), 1);
  // One long request beside three that wait for each other, in no order.
  assert.equal(longestChain([{ from: 21, to: 30 }, { from: 0, to: 100 }, { from: 0, to: 10 }, { from: 10, to: 20 }]), 3);
});

test("a group runs over what it names, and only over that", () => {
  const all = { only: Object.keys(GROUPS), device: ["desktop", "phone"], history: ["small", "large"], rtts: [0, 40, 150] };
  const count = {};
  for (const { group } of conditions(all)) count[group] = (count[group] ?? 0) + 1;
  assert.deepEqual(count, { switch: 12, "switch-many": 2, "deep-link": 6, "deep-link-conversation": 6, "key-echo": 3, stream: 1, conversation: 1, tail: 1 });
  assert.deepEqual(conditions({ ...all, only: ["key-echo"], rtts: [40] }), [{ group: "key-echo", device: "desktop", history: "small", rtt: 40 }]);
});

test("there are as many terminals as asked for, each with its own session, and three without a word", () =>
  withDaemon({ terminals: 20 }, async (daemon, origin) => {
    const { terms } = await (await fetch(`${origin}/api/terms`)).json();
    assert.equal(terms.length, 20);
    assert.equal(new Set(terms.map((t) => t.session_id)).size, 20);
    assert.deepEqual(terms.slice(0, 4).map((t) => [t.id, t.harness]), [["t1", "omp"], ["t2", "claude"], ["t3", "codex"], ["t4", "omp"]]);
    assert.deepEqual([...new MockDaemon({ dist, lines: 200 }).terminals.keys()], ["t1", "t2", "t3"]);
  }));

test("the probe tells an unpark before the new pane from one after it, and leaves new connections out", async () => {
  const kept = ["window", "document", "WebSocket", "requestAnimationFrame"].map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]);
  const put = (k, value) => Object.defineProperty(globalThis, k, { configurable: true, writable: true, value });
  const sent = [];
  class Socket {
    constructor(id) {
      this.url = `ws://x/api/terms/${id}/ws?ticket=1`;
    }
    send(data) {
      sent.push(data);
    }
  }
  let shown = "t1";
  let frame = null;
  try {
    put("window", { addEventListener() {} });
    put("document", { querySelector: (q) => (q.includes("term-shell") && q.includes(`"${shown}"`) ? {} : null) });
    put("WebSocket", Socket);
    put("requestAnimationFrame", (fn) => {
      frame = fn;
    });
    installProbe();
    const P = globalThis.window.__kbPerf;
    /** One switch: what happens in it, then the watch that gives up at once says what it counted. */
    const during = async (body) => {
      P.watch({ what: "terminal", marker: "never", own: "never", from: "now", restMs: 0, timeoutMs: -1 });
      body();
      frame();
      const { unparks, unparksEarly } = await P.result;
      return [unparks, unparksEarly];
    };
    const [t2, t3] = [new Socket("t2"), new Socket("t3")];
    assert.deepEqual(await during(() => t2.send('{"t":"park"}')), [0, 0]);
    assert.deepEqual(await during(() => t2.send('{"t":"unpark"}')), [1, 1]);
    assert.deepEqual(await during(() => t2.send('{"t":"park"}')), [0, 0]);
    assert.deepEqual(
      await during(() => {
        shown = "t2";
        t2.send('{"t":"unpark"}');
      }),
      [1, 0],
    );
    // Asked to be silent at its hello, within the same switch: a connection that was not open before.
    assert.deepEqual(await during(() => ["park", "unpark"].forEach((t) => t3.send(JSON.stringify({ t })))), [0, 0]);
    assert.equal(sent.length, 6, "every frame still goes out");
  } finally {
    for (const [k, d] of kept) {
      if (d) Object.defineProperty(globalThis, k, d);
      else delete globalThis[k];
    }
  }
});

test("the probe counts the components React drew again and the new ones, and none that was passed over", async () => {
  const kept = ["window", "document", "WebSocket", "requestAnimationFrame"].map((k) => [k, Object.getOwnPropertyDescriptor(globalThis, k)]);
  const put = (k, value) => Object.defineProperty(globalThis, k, { configurable: true, writable: true, value });
  let frame = null;
  /** A piece of React's tree. `was`: the same piece before the commit. */
  const fiber = (tag, flags, children = [], was = null) => {
    const f = { tag, flags, child: children[0] ?? null, sibling: null, alternate: was };
    children.forEach((c, i) => {
      c.sibling = children[i + 1] ?? null;
    });
    return f;
  };
  try {
    put("window", { addEventListener() {} });
    put("document", { querySelector: () => null });
    put("WebSocket", class {
      send() {}
    });
    put("requestAnimationFrame", (fn) => {
      frame = fn;
    });
    installProbe();
    const P = globalThis.window.__kbPerf;
    const hook = globalThis.window.__REACT_DEVTOOLS_GLOBAL_HOOK__;
    const before = { leaf: fiber(0, 1), old: fiber(0, 1) };
    before.passed = fiber(0, 1, [before.leaf]);
    before.root = fiber(3, 0, [before.passed, before.old]);
    // `passed` was cloned and not drawn (what it holds is the same), `old` was drawn, and it now holds two new ones and an element.
    const made = fiber(5, 1, [fiber(0, 1), fiber(15, 1)]);
    const now = fiber(3, 0, [fiber(0, 0, [before.leaf], before.passed), fiber(0, 1, [made], before.old)], before.root);
    hook.onCommitFiberRoot(1, { current: now });
    P.watch({ what: "terminal", marker: "never", own: "never", from: "now", restMs: 0, timeoutMs: -1 });
    hook.onCommitFiberRoot(1, { current: now });
    frame();
    const { redraws, mounts } = await P.result;
    assert.deepEqual([redraws, mounts], [1, 2], "and nothing of the commit before the watch");
  } finally {
    for (const [k, d] of kept) {
      if (d) Object.defineProperty(globalThis, k, d);
      else delete globalThis[k];
    }
  }
});

test("the line costs a round trip per request", () =>
  withDaemon({}, async (daemon) => {
    const link = await startLink(daemon.port, 60);
    try {
      const url = `http://127.0.0.1:${link.port}/api/identity`;
      await (await fetch(url)).json();
      const from = performance.now();
      assert.equal((await (await fetch(url)).json()).terminal_admitted, true);
      assert.ok(performance.now() - from >= 55);
    } finally {
      await link.close();
    }
  }));

test("the tail with a cursor adds up to the tail without one", () => {
  const whole = new LiveTail("s", 5);
  const parts = new LiveTail("s", 5);
  let held = [];
  let cursor = null;
  for (let i = 0; i < 20; i += 1) {
    const all = whole.tail(new URLSearchParams());
    const part = parts.tail(new URLSearchParams(cursor === null ? {} : { cursor }));
    if (part.unchanged) assert.deepEqual(part.turns, []);
    else held = part.delta ? [...held.filter((t) => !t.provisional), ...part.turns] : part.turns;
    cursor = part.cursor;
    assert.deepEqual(held, all.turns);
  }
  assert.ok(held.length > 6, "turns were closed meanwhile");
});

test("a difference is claimed only when the ranges do not touch", () => {
  assert.equal(verdict(stat([10, 11, 12]), stat([7, 8, 9]), "less"), " **better**");
  assert.equal(verdict(stat([10, 11, 12]), stat([7, 8, 10]), "less"), "");
  assert.equal(verdict(stat([10, 11, 12]), stat([13, 14, 15]), "less"), " **worse**");
  assert.equal(verdict(stat([10, 11, 12]), stat([13, 14, 15]), "more"), " **better**");
  assert.equal(verdict(stat([10, 11]), stat([1, 2]), "less"), "", "two rounds prove nothing");
  const row = (side, round, warmup, rightMs) => ({ scenario: "switch-back", group: "switch", device: "phone", history: "small", rtt: 40, side, round, warmup, values: { rightMs } });
  const summary = render([
    {
      labels: { base: "main", head: "topic" },
      runs: 3,
      phoneCpu: 4,
      machine: { cpu: "x", cores: 2, browser: "1" },
      results: [row("base", 0, true, 9999), ...[1, 2, 3].flatMap((n) => [row("base", n, false, 500 + n), row("head", n, false, 40 + n)])],
      failures: [],
    },
  ]);
  assert.match(summary, /\| phone \| small \| 40 ms \| base \| 502 \(501 to 503\) \|/);
  assert.match(summary, /\| head \| 42 \(41 to 43\) \*\*better\*\* \|/);
});
