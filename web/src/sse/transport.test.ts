// @vitest-environment jsdom
//
// CT — direct-mode (in-tab) bfcache parity: startShared already wires
// pagehide/pageshow (transport.ts's own module doc); this asserts startDirect
// gets the same restore-on-resume behaviour, adapted (no worker port to
// rejoin — the CORE itself froze with the page, so a persisted pageshow
// forces a disconnect+reconnect + resync instead of a port handshake).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTransport, type TransportSink } from "./transport";
import type { DaemonSnapshot, EventEnvelope, TabToWorker, WorkerToTab } from "./protocol";

type Conn = { url: string; fail: () => void };

/// Same shape as core.test.ts's fakeDaemon — a real `Response`-like object
/// (headers/redirected/url) whose body only ends when the request is
/// aborted, so `t.stop()` / a forced reconnect actually unblocks the
/// pending `readSseStream` read.
function fakeFetch() {
  const conns: Conn[] = [];
  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    let controller!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        controller = c;
      },
    });
    const safely = (f: () => void) => {
      try {
        f();
      } catch {
        // already closed/errored
      }
    };
    init?.signal?.addEventListener("abort", () =>
      safely(() => controller.error(new DOMException("x", "AbortError"))),
    );
    conns.push({
      url: String(input),
      fail: () => safely(() => controller.error(new Error("net"))),
    });
    return {
      ok: true,
      status: 200,
      body,
      headers: new Headers({ "content-type": "text/event-stream" }),
      redirected: false,
      url: String(input),
    } as unknown as Response;
  }) as typeof fetch;
  return { fetchImpl, conns };
}

function recorderSink() {
  const events: EventEnvelope[] = [];
  const statuses: DaemonSnapshot[] = [];
  let resyncCount = 0;
  const sink: TransportSink = {
    event: (e) => events.push(e),
    status: (s) => statuses.push(s),
    snapshot: () => {},
    resync: () => {
      resyncCount++;
    },
  };
  return { sink, events, statuses, resyncCount: () => resyncCount };
}

async function settle(rounds = 10) {
  for (let i = 0; i < rounds; i++) await Promise.resolve();
}

function pageshow(persisted: boolean) {
  window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted }));
}

// vitest's jsdom environment doesn't expose a working `localStorage` global
// (Node 20.11+'s own built-in shadows jsdom's `window.localStorage` and
// needs a `--localstorage-file` flag this repo doesn't pass) — every other
// jsdom test here that touches storage stubs it explicitly; same pattern.
function stubLocalStorage() {
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => (store.has(k) ? store.get(k)! : null),
    setItem: (k: string, v: string) => {
      store.set(k, v);
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
    clear: () => store.clear(),
  });
}

beforeEach(() => {
  stubLocalStorage();
  // Force direct mode — the kill-switch documented at the top of
  // transport.ts — so this suite never touches a real SharedWorker.
  localStorage.setItem("kb:sse:transport", "direct");
});

afterEach(() => {
  vi.unstubAllGlobals();
});

class FakePort {
  sent: TabToWorker[] = [];
  onmessage: ((ev: { data: WorkerToTab }) => void) | null = null;
  postMessage(msg: TabToWorker) {
    this.sent.push(msg);
  }
  close() {}
  deliver(msg: WorkerToTab) {
    this.onmessage?.({ data: msg });
  }
  kinds(): string[] {
    return this.sent.map((m) => m.kind);
  }
}

describe("shared transport", () => {
  const ports: FakePort[] = [];
  beforeEach(() => {
    localStorage.removeItem("kb:sse:transport");
    ports.length = 0;
    vi.useFakeTimers();
    vi.stubGlobal(
      "SharedWorker",
      class {
        port = new FakePort();
        constructor() {
          ports.push(this.port);
        }
      },
    );
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  function start() {
    const t = createTransport({ daemons: ["http://d1"], sink: recorderSink().sink });
    ports[0].deliver({ kind: "snapshot", v: 1, daemons: [] });
    return t;
  }
  const event = (id: string, type: string): WorkerToTab => ({
    kind: "event",
    event: { daemonUrl: "http://d1", type, payload: {}, id, at: 0 },
  });
  const cursor = () => localStorage.getItem("kb:lid:http://d1");

  it("asks the worker to wake on focus, on network return and when visible", () => {
    const t = start();
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new Event("online"));
    document.dispatchEvent(new Event("visibilitychange"));
    expect(ports[0].kinds()).toEqual(["hello", "wake", "wake", "wake"]);
    t.stop();
    window.dispatchEvent(new Event("focus"));
    expect(ports[0].kinds().filter((k) => k === "wake")).toHaveLength(3);
  });

  it("tells the worker about ticks only when the answer changes, and again on a fresh port", () => {
    const t = start();
    expect(t.mode).toBe("shared");
    t.setTicks(true);
    expect(ports[0].kinds()).toEqual(["hello"]);
    t.setTicks(false);
    t.setTicks(false);
    expect(ports[0].sent.slice(1)).toEqual([{ kind: "ticks", want: false }]);

    pageshow(true);
    expect(ports).toHaveLength(2);
    expect(ports[1].kinds()).toEqual(["hello", "ticks"]);
    t.stop();
  });

  it("mirrors the last cursor of a burst, and never a tick's", () => {
    const t = start();
    const writes = vi.spyOn(localStorage, "setItem");
    for (const id of ["5", "6", "7"]) ports[0].deliver(event(id, "note.created"));
    expect(cursor()).toBe("5");
    vi.advanceTimersByTime(1000);
    expect(cursor()).toBe("7");
    for (const id of ["8", "9"]) {
      ports[0].deliver(event(id, "metrics.tick"));
      vi.advanceTimersByTime(1000);
    }
    expect(cursor()).toBe("7");
    expect(writes).toHaveBeenCalledTimes(2);
    t.stop();
  });

  it("a gap inside the window drops the cursor for good", () => {
    const t = start();
    ports[0].deliver(event("5", "note.created"));
    ports[0].deliver(event("6", "note.created"));
    ports[0].deliver({ kind: "resync", daemonUrl: "http://d1" });
    vi.advanceTimersByTime(1000);
    expect(cursor()).toBeNull();
    t.stop();
  });
});

describe("direct transport — bfcache restore parity", () => {
  it("forces a disconnect+reconnect and resyncs on a persisted pageshow", async () => {
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const { sink, resyncCount } = recorderSink();
    const t = createTransport({ daemons: ["http://d1"], sink });
    expect(t.mode).toBe("direct");
    await settle();
    expect(f.conns).toHaveLength(1);
    expect(resyncCount()).toBe(0);

    pageshow(true);
    await settle();

    expect(f.conns).toHaveLength(2); // the stale connection dropped, a fresh one opened
    expect(resyncCount()).toBe(1);
    t.stop();
  });

  it("a non-persisted pageshow (an ordinary nav, not a bfcache restore) does nothing", async () => {
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const { sink, resyncCount } = recorderSink();
    const t = createTransport({ daemons: ["http://d1"], sink });
    await settle();
    expect(f.conns).toHaveLength(1);

    pageshow(false);
    await settle();

    expect(f.conns).toHaveLength(1); // no reconnect
    expect(resyncCount()).toBe(0);
    t.stop();
  });

  it("reconnects EVERY configured daemon, not just the first", async () => {
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const { sink } = recorderSink();
    const t = createTransport({ daemons: ["http://d1", "http://d2"], sink });
    await settle();
    expect(f.conns).toHaveLength(2);

    pageshow(true);
    await settle();

    expect(f.conns).toHaveLength(4);
    expect(new Set(f.conns.map((c) => c.url.split("?")[0].replace("/api/events", "")))).toEqual(
      new Set(["http://d1", "http://d2"]),
    );
    t.stop();
  });

  it("retries a login answer at once when the window gets focus", async () => {
    let calls = 0;
    vi.stubGlobal("fetch", (async (input: RequestInfo | URL) => {
      calls++;
      return {
        ok: false,
        status: 401,
        body: null,
        headers: new Headers(),
        redirected: false,
        url: String(input),
      } as unknown as Response;
    }) as typeof fetch);
    const t = createTransport({ daemons: ["http://d1"], sink: recorderSink().sink });
    await settle();
    expect(calls).toBe(1);

    window.dispatchEvent(new Event("focus"));
    await settle();

    expect(calls).toBe(2);
    t.stop();
  });

  it("stop() removes the listeners — a later pageshow is a no-op", async () => {
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const { sink, resyncCount } = recorderSink();
    const t = createTransport({ daemons: ["http://d1"], sink });
    await settle();
    t.stop();

    pageshow(true);
    await settle();

    expect(resyncCount()).toBe(0);
  });

  it("does not register duplicate listeners for a single transport instance", async () => {
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const { sink, resyncCount } = recorderSink();
    const t = createTransport({ daemons: ["http://d1"], sink });
    await settle();

    pageshow(true);
    await settle();
    // Exactly one resync per persisted pageshow — a duplicate listener
    // would double-fire this.
    expect(resyncCount()).toBe(1);
    t.stop();
  });
});

describe("safe mode (BPH-A1)", () => {
  it("forces the direct host even when a SharedWorker exists (still one stream)", async () => {
    localStorage.removeItem("kb:sse:transport");
    localStorage.setItem("kb:safe", "1");
    vi.stubGlobal(
      "SharedWorker",
      class {
        port = new FakePort();
      },
    );
    const f = fakeFetch();
    vi.stubGlobal("fetch", f.fetchImpl);
    const t = createTransport({ daemons: ["http://d1"], sink: recorderSink().sink });
    await settle();
    expect(t.mode).toBe("direct");
    expect(f.conns).toHaveLength(1);
    t.stop();
  });
});
