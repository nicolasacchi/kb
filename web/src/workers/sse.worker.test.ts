// The SharedWorker's fan-out: every event goes to every tab, except the 1 Hz
// tick, which goes only to the tabs that did not opt out of it.
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { CoreSink } from "../sse/core";
import { SSE_PROTOCOL_V, TICK_EVENT, type TabToWorker, type WorkerToTab } from "../sse/protocol";

const h = vi.hoisted(() => ({ sink: null as unknown, wake: vi.fn() }));
vi.mock("../sse/core", () => ({
  memoryCursorStore: () => ({}),
  SseCore: class {
    constructor(opts: { sink: unknown }) {
      h.sink = opts.sink;
    }
    setDaemons() {}
    wake = h.wake;
    snapshots() {
      return [];
    }
  },
}));

class FakePort {
  received: WorkerToTab[] = [];
  onmessage: ((ev: { data: TabToWorker }) => void) | null = null;
  addEventListener() {}
  postMessage(msg: WorkerToTab) {
    this.received.push(msg);
  }
  say(msg: TabToWorker) {
    this.onmessage?.({ data: msg });
  }
  types(): string[] {
    return this.received.flatMap((m) => (m.kind === "event" ? [m.event.type] : []));
  }
}

const scope: { onconnect?: (ev: { ports: FakePort[] }) => void } = {};
beforeAll(async () => {
  vi.stubGlobal("self", scope);
  await import("./sse.worker");
});

function join(): FakePort {
  const port = new FakePort();
  scope.onconnect?.({ ports: [port] });
  port.say({ kind: "hello", v: SSE_PROTOCOL_V, buildSha: "t", daemons: ["http://d1"], cursors: {} });
  return port;
}
const send = (type: string) =>
  (h.sink as CoreSink).event({ daemonUrl: "http://d1", type, payload: {}, id: "1", at: 0 });

describe("sse worker fan-out", () => {
  let awake: FakePort;
  let asleep: FakePort;
  beforeEach(() => {
    awake = join();
    asleep = join();
    asleep.say({ kind: "ticks", want: false });
  });

  it("answers a hello with the snapshot first", () => {
    expect(awake.received[0].kind).toBe("snapshot");
  });

  it("keeps the tick from a port that opted out, and nothing else", () => {
    send(TICK_EVENT);
    send("note.created");
    expect(awake.types()).toEqual([TICK_EVENT, "note.created"]);
    expect(asleep.types()).toEqual(["note.created"]);
  });

  it("resumes the tick when the port asks for it again", () => {
    asleep.say({ kind: "ticks", want: true });
    send(TICK_EVENT);
    expect(asleep.types()).toEqual([TICK_EVENT]);
  });
});

describe("sse worker wake", () => {
  it("wakes the core on a wake message and on a later hello, never on the first", async () => {
    // A fresh worker: the one above already has its core.
    vi.resetModules();
    vi.stubGlobal("self", scope);
    await import("./sse.worker");
    h.wake.mockClear();

    const first = join();
    expect(h.wake).not.toHaveBeenCalled();
    first.say({ kind: "wake" });
    expect(h.wake).toHaveBeenCalledTimes(1);
    join();
    expect(h.wake).toHaveBeenCalledTimes(2);
  });
});
