// T14 — the pure stream machine: 12 pinned behaviours with fake
// effects (socket, tickets, timers, randomness). No xterm, no DOM.

import { describe, expect, it } from "vitest";
import { encodeBinaryFrame } from "./wire";
import {
  QUEUE_MAX_BYTES,
  TermSession,
  type SessionCallbacks,
  nextDelay,
  NUDGE_GAP_MS,
  QUICK_MAX_BACKOFF_MS,
  QUICK_MS,
  type SessionEffects,
  type SessionSocket,
  type SocketHandlers,
  type TermSink,
  WRITE_BATCH_MAX_BYTES,
  WRITE_BATCH_MAX_PAYLOADS,
} from "./session";
import { TermsApiError } from "../api/terms";

async function flush(): Promise<void> {
  for (let i = 0; i < 10; i += 1) await Promise.resolve();
}

interface FakeTimer {
  id: number;
  fn: () => void;
  ms: number;
  cleared: boolean;
  fired: boolean;
}

class FakeSocket implements SessionSocket {
  handlers: SocketHandlers;
  sent: string[] = [];
  closeCodes: number[] = [];
  constructor(handlers: SocketHandlers) {
    this.handlers = handlers;
  }
  send(data: string): void {
    this.sent.push(data);
  }
  close(code = 1000): void {
    this.closeCodes.push(code);
  }
  pushBinary(offset: number, bytes: Uint8Array | string): void {
    const payload = typeof bytes === "string" ? new TextEncoder().encode(bytes) : bytes;
    this.handlers.onMessageBinary(encodeBinaryFrame(offset, payload));
  }
  pushText(frame: unknown): void {
    this.handlers.onMessageText(typeof frame === "string" ? frame : JSON.stringify(frame));
  }
  closeFromServer(code: number, reason = ""): void {
    this.handlers.onClose(code, reason);
  }
}

const PROFILE = {
  t: "profile", xterm: "6.0.0", serialize: "0.14.0", width: "unicode-graphemes@0.4.0",
  image: "0.9.0", cols: 120, rows: 40, scrollback: 50000,
  scroll_on_erase_in_display: true, cell_px_w: 9, cell_px_h: 18, theme: null,
};

interface SetupOptions {
  random?: () => number;
  callbacks?: Partial<SessionCallbacks>;
  profile?: "phone";
  inflate?: SessionEffects["inflate"];
}

function setup(opts: SetupOptions = {}) {
  const calls: Array<[string, ...unknown[]]> = [];
  const sink: TermSink = {
    write: (data, done) => {
      calls.push(["write", Array.from(data)]);
      done();
    },
    reset: () => calls.push(["reset"]),
    resize: (cols, rows) => calls.push(["resize", cols, rows]),
  };
  const timers: FakeTimer[] = [];
  let nextTimer = 1;
  const sockets: FakeSocket[] = [];
  const urls: string[] = [];
  let ticketSeq = 0;
  const mintedTickets: string[] = [];
  let mintError: unknown = null;
  const transients: string[] = [];
  const clock = { t: 1_000_000 };
  const effects: SessionEffects = {
    openSocket: (url, handlers) => {
      urls.push(url);
      const s = new FakeSocket(handlers);
      sockets.push(s);
      return s;
    },
    mintTicket: async () => {
      if (mintError) throw mintError;
      ticketSeq += 1;
      mintedTickets.push(`tick-${ticketSeq}`);
      return { ticket: `tick-${ticketSeq}` };
    },
    now: () => clock.t,
    setTimer: (fn, ms) => {
      const t: FakeTimer = { id: nextTimer, fn, ms, cleared: false, fired: false };
      nextTimer += 1;
      timers.push(t);
      return t;
    },
    clearTimer: (h) => {
      (h as FakeTimer).cleared = true;
    },
    random: opts.random ?? (() => 0.5),
    inflate: opts.inflate,
  };
  const session = new TermSession({
    termId: "t1",
    profile: opts.profile,
    sink,
    effects,
    callbacks: {
      onState: () => {},
      onTransient: (m) => transients.push(m),
      ...opts.callbacks,
    },
  });
  const pendingTimer = (ms: number): FakeTimer | undefined =>
    timers.find((t) => t.ms === ms && !t.cleared && !t.fired);
  const fire = (ms: number): void => {
    const t = pendingTimer(ms);
    if (!t) throw new Error(`no pending timer for ${ms}ms (have ${timers.map((x) => x.ms).join(",")})`);
    t.fired = true;
    t.fn();
  };
  return {
    session, sink, calls, timers, sockets, urls, mintedTickets, transients,
    setMintError: (e: unknown) => {
      mintError = e;
    },
    pendingTimer, fire,
    advance: (ms: number): void => {
      clock.t += ms;
    },
  };
}

/** Drive a fresh session to `live` via a full seed join. */
async function goLive(h: ReturnType<typeof setup>): Promise<FakeSocket> {
  h.session.start();
  await flush();
  const s = h.sockets[h.sockets.length - 1];
  s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
  s.pushText(PROFILE);
  // Seed captured at stream position X=105; live bytes continue at X.
  s.pushText({ t: "seed", offset: 105, len: 5 });
  s.pushBinary(105, "hello");
  await flush();
  return s;
}

describe("TermSession", () => {
  it("reports the viewer id each hello names (null from an older tap)", async () => {
    const seen: Array<string | null> = [];
    const h = setup({ callbacks: { onViewer: (v) => seen.push(v) } });
    h.session.start();
    await flush();
    const s = h.sockets[h.sockets.length - 1];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, viewer: "ws-abc1234567" });
    expect(seen).toEqual(["ws-abc1234567"]);
    // A tap that predates the field says nothing: the Drive layer must see null,
    // never a stale id from the previous socket.
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, viewer: 5 });
    expect(seen).toEqual(["ws-abc1234567", null, null]);
  });

  it("in-order data advances applied", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushBinary(105, "x");
    await flush();
    expect(h.session.getState().applied).toBe(106);
    expect(h.calls.at(-1)).toEqual(["write", [120]]);
  });

  it("absorbs a 37-byte rewind overlap exactly", async () => {
    const h = setup();
    const s = await goLive(h);
    // applied = 105; rewind 37 -> off 68, 50-byte payload.
    const payload = new TextEncoder().encode("A".repeat(50));
    s.pushBinary(68, payload);
    await flush();
    expect(h.session.getState().applied).toBe(105 + 13);
    expect(h.calls.at(-1)).toEqual(["write", Array.from(payload.subarray(37))]);
    expect(h.session.getState().gaps).toBe(0);
  });

  it("off > applied closes, discards applied and rejoins FULL (no from)", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushBinary(999, "far");
    expect(h.session.getState().gaps).toBe(1);
    expect(s.closeCodes).toEqual([1000]);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const url = h.urls[h.urls.length - 1];
    expect(url).not.toContain("from=");
    expect(h.mintedTickets.length).toBe(2);
  });

  it("seed resets once; a resume (no seed) never resets", async () => {
    const h = setup();
    const s = await goLive(h);
    expect(h.calls.filter((c) => c[0] === "reset")).toHaveLength(1);
    expect(h.session.getState().resets).toBe(1);
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const s2 = h.sockets[h.sockets.length - 1];
    expect(h.urls[h.urls.length - 1]).toContain("from=105");
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s2.pushBinary(105, "x");
    expect(h.session.getState().resets).toBe(1);
    expect(h.calls.filter((c) => c[0] === "reset")).toHaveLength(1);
  });

  it("epoch change discards applied; the next connect omits from", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    expect(h.urls[1]).toContain("from=105");
    const s2 = h.sockets[1];
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E2", harness: "omp", bound_sid: null });
    expect(h.session.getState().applied).toBe(0);
    s2.closeFromServer(1000);
    h.fire(h.pendingTimer(500)?.ms ?? 500);
    await flush();
    expect(h.urls[2]).not.toContain("from=");
  });

  it("a resume connect carries the stored epoch next to from", async () => {
    const h = setup();
    const s = await goLive(h); // hello epoch E1, seed at 105
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const params = new URL(h.urls[1]).searchParams;
    expect(params.get("from")).toBe("105");
    expect(params.get("epoch")).toBe("E1");
    expect(params.has("mseq")).toBe(false); // no marker seen yet
  });

  it("a phone asks for its history on the first join, a resume and a full rejoin; a desktop never does", async () => {
    const queries = async (profile?: "phone"): Promise<string[]> => {
      const h = setup({ profile });
      const s = await goLive(h);
      s.closeFromServer(1000);
      h.fire(250);
      await flush();
      h.session.rejoinFull();
      await flush();
      return h.urls.map((u) => new URL(u).search);
    };
    expect(await queries("phone")).toEqual([
      "?ticket=tick-1&profile=phone&history=2000",
      "?ticket=tick-2&from=105&epoch=E1&profile=phone",
      "?ticket=tick-3&profile=phone",
    ]);
    expect(await queries()).toEqual([
      "?ticket=tick-1&history=2000",
      "?ticket=tick-2&from=105&epoch=E1",
      "?ticket=tick-3",
    ]);
  });

  it("a full join (no from) carries no epoch", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushBinary(999, "far"); // gap: applied discarded, next join is FULL
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const params = new URL(h.urls[h.urls.length - 1]).searchParams;
    expect(params.has("from")).toBe(false);
    expect(params.has("epoch")).toBe(false);
    expect(params.has("mseq")).toBe(false);
  });

  it("the newest applied marker seq rides the resume as mseq and never lowers", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushText({ t: "resize", seq: 3, offset: 105, cols: 100, rows: 30 });
    s.pushText({ t: "gfxreset", seq: 5, gen: 1, offset: 105 });
    s.pushText({ t: "sizechanged", seq: 4, cols: 100, rows: 30, by: "v", offset: 105 });
    await flush();
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const params = new URL(h.urls[1]).searchParams;
    expect(params.get("epoch")).toBe("E1");
    expect(params.get("mseq")).toBe("5");
  });

  it("an epoch change drops the old epoch's mseq; the new epoch resumes under its own", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushText({ t: "resize", seq: 9, offset: 105, cols: 100, rows: 30 });
    await flush();
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const s2 = h.sockets[1];
    // The tap restarted: new epoch, full join (seed) on this connection.
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E2", harness: "omp", bound_sid: null });
    s2.pushText(PROFILE);
    s2.pushText({ t: "seed", offset: 40, len: 2 });
    s2.pushBinary(40, "ok");
    await flush();
    s2.closeFromServer(1000);
    h.fire(h.pendingTimer(500)?.ms ?? 500);
    await flush();
    const params = new URL(h.urls[2]).searchParams;
    expect(params.get("from")).toBe("40");
    expect(params.get("epoch")).toBe("E2");
    expect(params.has("mseq")).toBe(false);
  });

  it("in a hidden tab backoff is 250,500,1000,... capped at 10000 (jitter 0) and resets only after >=5s live", async () => {
    const h = setup({ random: () => 0.5 });
    const s = await goLive(h);
    h.session.setHidden(true);
    s.closeFromServer(1000);
    // attempts 0..7: 250,500,1000,2000,4000,8000,10000,10000.
    const expected = [250, 500, 1000, 2000, 4000, 8000, 10000, 10000];
    for (let i = 0; i < expected.length; i += 1) {
      const ms = expected[i];
      expect(h.pendingTimer(ms), `step ${i} expects ${ms}ms`).toBeDefined();
      h.fire(ms);
      await flush();
      const sock = h.sockets[h.sockets.length - 1];
      sock.closeFromServer(1000);
    }
    expect(h.session.getState().attempt).toBe(8);
    // Live again, but attempt must NOT reset before 5s live elapses.
    const s2 = h.sockets[h.sockets.length - 1];
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    // A resume join needs no seed; the first in-order data frame marks live.
    s2.pushBinary(105, "q");
    expect(h.session.getState().phase).toBe("live");
    expect(h.session.getState().attempt).toBe(8);
    h.fire(5000);
    expect(h.session.getState().attempt).toBe(0);
  });

  it("jitter scales the base delay to [0.8, 1.2)", async () => {
    const lo = setup({ random: () => 0 });
    const sLo = await goLive(lo);
    sLo.closeFromServer(1000);
    // round(250 * 0.8) = 200.
    expect(lo.pendingTimer(200)).toBeDefined();
    const hi = setup({ random: () => 0.999999 });
    const sHi = await goLive(hi);
    sHi.closeFromServer(1000);
    // round(250 * 1.2) = 300, never above the cap band.
    const delays = hi.timers.filter((t) => !t.cleared && !t.fired && t.ms >= 200 && t.ms <= 300).map((t) => t.ms);
    expect(delays).toContain(300);
  });

  it("a second data frame does not re-arm the 5s reset (armed once per generation)", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1000);
    h.fire(250);
    await flush();
    const s2 = h.sockets[h.sockets.length - 1];
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s2.pushBinary(105, "a");
    const armed = h.pendingTimer(5000);
    expect(armed).toBeDefined();
    // More frames on the same generation must keep the ORIGINAL timer.
    s2.pushBinary(106, "b");
    s2.pushBinary(107, "c");
    expect(h.pendingTimer(5000)).toBe(armed);
    expect(armed!.cleared).toBe(false);
    h.fire(5000);
    expect(h.session.getState().attempt).toBe(0);
  });

  it("a resumed (seedless) connection is live from hello and accepts input", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const s2 = h.sockets[h.sockets.length - 1];
    expect(h.urls[h.urls.length - 1]).toContain("from=105");
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    // hello is the connection's first frame: live (a resume of an idle
    // terminal is answered with hello alone).
    expect(h.session.getState().phase).toBe("live");
    s2.pushBinary(105, "x");
    expect(h.session.getState().phase).toBe("live");
    expect(h.session.sendInput("y")).toBe(true);
    expect(s2.sent).toEqual(['{"t":"input","data":"y"}']);
  });

  it("mints exactly one new ticket per attempt", async () => {
    const h = setup();
    const s = await goLive(h);
    expect(h.mintedTickets).toEqual(["tick-1"]);
    s.closeFromServer(1000);
    h.fire(250);
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(h.sockets).toHaveLength(2);
    expect(h.urls[1]).not.toContain("ticket=tick-1");
  });

  it("exit ends the stream permanently: no reconnect, no further tickets", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushText({ t: "exit", seq: 3, code: 3, offset: 105 });
    expect(h.session.getState().phase).toBe("ended");
    expect(h.session.getState().caption).toBe("exited (code 3)");
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    s.closeFromServer(1000);
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
  });

  it("ticket 404 blocks with 'terminal disabled' and zero further attempts", async () => {
    const h = setup();
    h.setMintError(new TermsApiError(404, null, "404 Not Found"));
    h.session.start();
    await flush();
    expect(h.session.getState().phase).toBe("blocked");
    expect(h.session.getState().caption).toBe("blocked: terminal disabled");
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    expect(h.sockets).toHaveLength(0);
  });

  it("ticket 404 with a terminal-not-found problem blocks as 'terminal not found'", async () => {
    const h = setup();
    h.setMintError(new TermsApiError(404, "urn:kb:errors:terminal-not-found", "Not Found"));
    h.session.start();
    await flush();
    expect(h.session.getState().phase).toBe("blocked");
    expect(h.session.getState().caption).toBe("blocked: terminal not found");
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    expect(h.sockets).toHaveLength(0);
  });

  it("a seed cut short by a lost socket rejoins FULL (no stale from)", async () => {
    const h = setup();
    const s = await goLive(h);
    // A later seed on the same socket (server re-seed) is interrupted
    // after 2 of 50 bytes; the stale applied offset must not survive.
    s.pushText({ t: "seed", offset: 500, len: 50 });
    s.pushBinary(500, "ab");
    await flush();
    expect(h.session.getState().applied).toBe(0);
    s.closeFromServer(1006);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    expect(h.urls[1]).not.toContain("from=");
    const s2 = h.sockets[1];
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s2.pushText({ t: "seed", offset: 3, len: 3 });
    s2.pushBinary(3, "abc");
    await flush();
    expect(h.session.getState().applied).toBe(3);
    s2.pushBinary(3, "de");
    await flush();
    expect(h.session.getState().applied).toBe(5);
  });

  it("ticket 403 blocks with 'not permitted'", async () => {
    const h = setup();
    h.setMintError(new TermsApiError(403, "urn:kb:errors:terminal-intent-required", "Forbidden"));
    h.session.start();
    await flush();
    expect(h.session.getState().caption).toBe("blocked: not permitted");
  });

  it("close 1012 reconnects with backoff and a fresh ticket carrying from", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1012);
    expect(h.session.getState().phase).toBe("reconnecting");
    h.fire(250);
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(h.urls[1]).toContain("from=105");
  });

  it("resize is applied inside the write queue, in order (write, resize, write)", async () => {
    const h = setup();
    const s = await goLive(h);
    h.calls.length = 0;
    s.pushBinary(105, "a");
    s.pushText({ t: "resize", seq: 1, offset: 106, cols: 80, rows: 24 });
    s.pushBinary(106, "b");
    await flush();
    expect(h.calls).toEqual([
      ["write", [97]],
      ["resize", 80, 24],
      ["write", [98]],
    ]);
  });

  it("unmount closes 1000, cancels timers and mints no further ticket", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.dispose();
    expect(s.closeCodes).toEqual([1000]);
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    for (const t of [...h.timers]) {
      if (!t.cleared) t.fn();
    }
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    s.closeFromServer(1000);
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
  });

  it("sendInput queues nothing before live; it sends the JSON input frame once live", async () => {
    const h = setup();
    h.session.start();
    await flush();
    expect(h.session.sendInput("x")).toBe(false);
    expect(h.transients).toEqual(["input dropped (not live)"]);
    const s = h.sockets[0];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText(PROFILE);
    s.pushText({ t: "seed", offset: 0, len: 1 });
    s.pushBinary(0, "z");
    expect(h.session.sendInput("x")).toBe(true);
    expect(s.sent).toEqual(['{"t":"input","data":"x"}']);
  });

  it("a large paste goes as several frames at once, in order; one that is not live sends none of it", async () => {
    const h = setup();
    const paste = `\x1b[200~${"a line of text\r".repeat(14_000)}end\x1b[201~`;
    expect(h.session.sendInput(paste)).toBe(false);
    const s = await goLive(h);
    expect(s.sent).toEqual([]);
    expect(h.session.sendInput(paste)).toBe(true);
    expect(s.sent.length).toBeGreaterThan(1);
    for (const f of s.sent) expect(f.length).toBeLessThan(64 * 1024);
    expect(s.sent.map((f) => (JSON.parse(f) as { data: string }).data).join("")).toBe(paste);
  });

  it("the first-frame watchdog budget exceeds the tap's 3000ms join wait", async () => {
    const h = setup();
    h.session.start();
    await flush();
    const wd = h.timers.find((t) => !t.cleared && !t.fired && t.ms > 3000 && t.ms !== 5000);
    expect(wd).toBeDefined();
    h.fire(wd!.ms);
    expect(h.sockets[0].closeCodes).toEqual([1000]);
    await flush();
    expect(h.session.getState().phase).toBe("reconnecting");
  });

  it("a full join slower than 3500ms (quiescence wait) attaches: one ticket, one socket, live", async () => {
    const h = setup();
    h.session.start();
    await flush();
    const s = h.sockets[0];
    // 3500 ms of silence: the watchdog must not have fired (fake clock).
    const wd = h.timers.find((t) => !t.cleared && !t.fired && t.ms > 3500);
    expect(wd).toBeDefined();
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText(PROFILE);
    s.pushText({ t: "seed", offset: 4, len: 4 });
    s.pushBinary(4, "abcd");
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    expect(h.sockets).toHaveLength(1);
    expect(h.session.getState().phase).toBe("live");
  });

  it("a hello-only resume stays live for 30s with no reconnect and accepts input", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1000);
    h.fire(250);
    await flush();
    const s2 = h.sockets[h.sockets.length - 1];
    expect(h.urls[h.urls.length - 1]).toContain("from=105");
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    // Fire every watchdog-sized timer: none may remain pending.
    expect(h.timers.filter((t) => !t.cleared && !t.fired && t.ms > 5000 && t.ms < 10_000)).toEqual([]);
    expect(h.mintedTickets).toHaveLength(2);
    expect(h.sockets).toHaveLength(2);
    expect(h.session.getState().phase).toBe("live");
    expect(h.session.sendInput("x")).toBe(true);
  });

  it("the first live byte after a seed is written, not dropped as overlap", async () => {
    const h = setup();
    const s = await goLive(h);
    expect(h.session.getState().applied).toBe(105);
    s.pushBinary(105, "k");
    await flush();
    expect(h.session.getState().applied).toBe(106);
    expect(h.calls.at(-1)).toEqual(["write", [107]]);
  });

  it("a seed chunk straddling the declared seed length rejoins FULL", async () => {
    const h = setup();
    h.session.start();
    await flush();
    const s = h.sockets[0];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText({ t: "seed", offset: 3, len: 3 });
    s.pushBinary(3, "abcdef");
    await flush();
    expect(h.session.getState().gaps).toBe(1);
    expect(s.closeCodes).toEqual([1000]);
    expect(h.session.getState().applied).toBe(0);
  });

  it("a short binary frame is a protocol error and rejoins FULL", async () => {
    const h = setup();
    const s = await goLive(h);
    s.handlers.onMessageBinary(new Uint8Array([1, 2, 3]));
    expect(h.session.getState().gaps).toBe(1);
    expect(s.closeCodes).toEqual([1000]);
  });
  it("a gap payload is discarded: no write call for the gap bytes", async () => {
    const h = setup();
    const s = await goLive(h);
    const writesBefore = h.calls.filter((c) => c[0] === "write").length;
    s.pushBinary(999, "far");
    await flush();
    expect(h.calls.filter((c) => c[0] === "write")).toHaveLength(writesBefore);
  });

  it("a len-0 seed goes live with applied at the seed offset", async () => {
    const h = setup();
    h.session.start();
    await flush();
    const s = h.sockets[0];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText({ t: "seed", offset: 77, len: 0 });
    await flush();
    expect(h.session.getState().phase).toBe("live");
    expect(h.session.getState().applied).toBe(77);
    expect(h.session.getState().resets).toBe(1);
    expect(h.calls.filter((c) => c[0] === "reset")).toHaveLength(1);
  });

  it("malformed text is ignored; gfxreset and error frames are ignored", async () => {
    const h = setup();
    const s = await goLive(h);
    const writesBefore = h.calls.filter((c) => c[0] === "write").length;
    s.handlers.onMessageText("not json");
    s.pushText({ t: "gfxreset", seq: 9, gen: 2, offset: 105 });
    s.pushText({ t: "error", code: "boom", msg: "synthetic" });
    await flush();
    expect(h.session.getState().phase).toBe("live");
    expect(h.session.getState().applied).toBe(105);
    expect(h.calls.filter((c) => c[0] === "write")).toHaveLength(writesBefore);
  });

  it("exit with null code renders 'exited' without a code", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushText({ t: "exit", seq: 3, code: null, offset: 105 });
    expect(h.session.getState().caption).toBe("exited");
    expect(h.session.getState().exitCode).toBeNull();
  });

  it("binary input is UTF-8 decoded to the pinned string frame", async () => {
    const h = setup();
    const s = await goLive(h);
    expect(h.session.sendInput(new Uint8Array([26]))).toBe(true);
    expect(s.sent).toEqual(['{"t":"input","data":"\\u001a"}']);
    expect(s.sent[0]).not.toContain('"0":');
  });

  it("frames after exit are ignored and mint no further ticket", async () => {
    const h = setup();
    const s = await goLive(h);
    s.pushText({ t: "exit", seq: 3, code: 3, offset: 105 });
    const appliedBefore = h.session.getState().applied;
    s.handlers.onMessageBinary(new Uint8Array(0).fill(0, 0, 0));
    const fake = s.handlers;
    // In-order binary after exit must not advance applied.
    fake.onMessageBinary(new Uint8Array([0, 0, 0, 0, 0, 0, 0, 105, 120]));
    await flush();
    expect(h.session.getState().applied).toBe(appliedBefore);
    expect(h.mintedTickets).toEqual(["tick-1"]);
  });

  it("frames after dispose are ignored; the old socket close mints nothing", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.dispose();
    expect(s.closeCodes).toEqual([1000]);
    // In-flight frame on the same gen must not resurrect anything.
    s.handlers.onMessageBinary(new Uint8Array([0, 0, 0, 0, 0, 0, 0, 105, 120]));
    s.pushText({ t: "seed", offset: 0, len: 1 });
    await flush();
    expect(h.session.getState().phase).toBe("live");
    expect(h.mintedTickets).toEqual(["tick-1"]);
  });

  it("frames after block are ignored (no resurrect to live)", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.block("viewer build differs from session profile");
    expect(h.session.getState().phase).toBe("blocked");
    s.handlers.onMessageBinary(new Uint8Array([0, 0, 0, 0, 0, 0, 0, 105, 120]));
    await flush();
    expect(h.session.getState().phase).toBe("blocked");
    expect(h.session.getState().applied).toBe(105);
  });

  it("rejoinFull closes the old socket 1000, mints fresh without from, ignores the stale close", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.rejoinFull();
    await flush();
    expect(s.closeCodes).toEqual([1000]);
    expect(h.session.getState().applied).toBe(0);
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    const url = h.urls[h.urls.length - 1];
    expect(url).not.toContain("from=");
    expect(h.sockets).toHaveLength(2);
    // The stale old-socket close must mint nothing and schedule nothing.
    s.closeFromServer(1000);
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(h.sockets).toHaveLength(2);
    expect(h.timers.filter((t) => !t.cleared && !t.fired && t.ms === 6000)).toHaveLength(1);
  });

  it("malformed resize/seed/profile do not poison the write queue", async () => {
    const h = setup();
    const s = await goLive(h);
    h.calls.length = 0;
    s.pushText({ t: "resize", seq: 1, offset: 105, cols: 0, rows: 24 });
    s.pushText({ t: "resize", seq: 2, offset: 105, cols: -1, rows: 24 });
    s.pushText({ t: "resize", seq: 3, offset: 105, cols: "80", rows: 24 });
    s.pushText({ t: "resize", seq: 4, offset: 105, rows: 24 });
    s.pushText({ t: "seed", offset: -5, len: 10 });
    s.pushText({ t: "seed", offset: 0, len: -1 });
    s.pushText({ t: "seed", offset: 2 ** 60, len: 3 });
    s.pushBinary(105, "ok");
    s.pushText({ t: "resize", seq: 5, offset: 107, cols: 80, rows: 24 });
    await flush();
    expect(h.calls).toEqual([
      ["write", [...new TextEncoder().encode("ok")]],
      ["resize", 80, 24],
    ]);
    expect(h.session.getState().applied).toBe(105 + 2);
  });

  it("a sink write throw does not starve later writes", async () => {
    const h = setup();
    const s = await goLive(h);
    // Replace the sink's write with one that throws once, then recovers.
    let throwsLeft = 1;
    const orig = h.sink.write.bind(h.sink);
    h.sink.write = (d, done) => {
      if (throwsLeft > 0) {
        throwsLeft -= 1;
        throw new Error("synthetic sink throw");
      }
      orig(d, done);
    };
    s.pushBinary(105, "a");
    s.pushBinary(106, "b");
    await flush();
    // One throw is swallowed; the second write still lands.
    expect(h.calls.filter((c) => c[0] === "write").map((c) => c[1])).toContainEqual([...new TextEncoder().encode("b")]);
  });

  it("T15: onFullJoin fires on a full join before its imagedefs, never on a resume", async () => {
    const order: string[] = [];
    const h = setup({
      callbacks: {
        onFullJoin: () => order.push("fulljoin"),
        onImageDef: (d) => order.push(`imagedef:${d.id}`),
        onGfxReset: (g) => order.push(`gfxreset:${g}`),
      },
    });
    h.session.start();
    await flush();
    const s = h.sockets[0];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.pushText(PROFILE);
    s.pushText({
      t: "imagedef", seq: 1, id: 7, gen: 1, sha256: "a".repeat(64), mime: "image/png",
      w: 4, h: 4, cols: 2, rows: 1, offset: 0,
    });
    s.pushText({ t: "seed", offset: 105, len: 5 });
    s.pushBinary(105, "hello");
    s.pushText({ t: "gfxreset", seq: 2, gen: 3, offset: 105 });
    await flush();
    expect(order).toEqual(["fulljoin", "imagedef:7", "gfxreset:3"]);
    // Resume: from=105 held, same epoch -> no onFullJoin.
    s.closeFromServer(1000);
    h.fire(h.pendingTimer(250)?.ms ?? 250);
    await flush();
    const s2 = h.sockets[1];
    expect(h.urls[1]).toContain("from=105");
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    await flush();
    expect(order.filter((o) => o === "fulljoin")).toHaveLength(1);
    // Epoch change: the next hello discards the offset -> a full join again.
    s2.closeFromServer(1000);
    h.fire(h.pendingTimer(500)?.ms ?? 500);
    await flush();
    const s3 = h.sockets[2];
    s3.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E2", harness: "omp", bound_sid: null });
    await flush();
    expect(order.filter((o) => o === "fulljoin")).toHaveLength(2);
  });
});

describe("nextDelay (T17)", () => {
  it("doubles from 250 ms, caps at 10 s, jitters within +/-20 percent", () => {
    const mid = () => 0.5;
    expect([0, 1, 2, 3, 4, 5, 6, 7, 20].map((a) => nextDelay(a, mid))).toEqual([
      250, 500, 1000, 2000, 4000, 8000, 10000, 10000, 10000,
    ]);
    for (let a = 0; a < 12; a += 1) {
      const base = Math.min(10_000, 250 * 2 ** a);
      expect(nextDelay(a, () => 0)).toBe(Math.round(base * 0.8));
      expect(nextDelay(a, () => 0.999999)).toBeLessThanOrEqual(Math.round(base * 1.2));
      expect(nextDelay(a, () => 0.999999)).toBeGreaterThan(base);
    }
  });

  it("a network-return trigger skips the pending backoff once", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1000);
    expect(h.session.getState().phase).toBe("reconnecting");
    const pending = h.pendingTimer(250);
    expect(pending).toBeDefined();
    const socketsBefore = h.sockets.length;
    h.session.kick();
    await flush();
    expect(pending?.cleared).toBe(true);
    expect(h.sockets.length).toBe(socketsBefore + 1);
    // The attempt still advanced: a flapping trigger cannot reset the backoff.
    expect(h.session.getState().attempt).toBe(1);
    // Nothing is waiting any more, so a second kick is a no-op.
    h.session.kick();
    await flush();
    expect(h.sockets.length).toBe(socketsBefore + 1);
  });

  it("kick leaves a live, ended or disposed session alone", async () => {
    const live = setup();
    await goLive(live);
    const n = live.sockets.length;
    live.session.kick();
    await flush();
    expect(live.sockets.length).toBe(n);

    const gone = setup();
    const gs = await goLive(gone);
    gs.closeFromServer(1000);
    gone.session.dispose();
    gone.session.kick();
    await flush();
    expect(gone.sockets.length).toBe(1);

    const ended = setup();
    const es = await goLive(ended);
    es.pushText({ t: "exit", seq: 3, code: 0, offset: 105 });
    expect(ended.session.getState().phase).toBe("ended");
    es.closeFromServer(1000);
    await flush();
    const sockets = ended.sockets.length;
    const tickets = ended.mintedTickets.length;
    ended.session.kick();
    await flush();
    expect(ended.sockets.length).toBe(sockets);
    expect(ended.mintedTickets.length).toBe(tickets);
  });
});

// FUTERMLIVE — liveness probe, hidden release, refusal captions.

/** Like goLive, but the tap advertises the pong capability on hello. */
async function goLivePong(h: ReturnType<typeof setup>): Promise<FakeSocket> {
  h.session.start();
  await flush();
  const s = h.sockets[h.sockets.length - 1];
  s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, pong: true });
  s.pushText(PROFILE);
  s.pushText({ t: "seed", offset: 105, len: 5 });
  s.pushBinary(105, "hello");
  await flush();
  return s;
}

const PING = '{"t":"ping"}';

describe("whether typed input has arrived", () => {
  it("costs one ping and the pong to it says yes; afterwards nothing is in doubt", async () => {
    const h = setup();
    const s = await goLivePong(h);
    expect(h.session.typedArrived()).toBeNull();
    h.session.sendInput("x");
    const arrived = h.session.typedArrived();
    expect(s.sent).toEqual(['{"t":"input","data":"x"}', PING]);
    s.pushText({ t: "pong" });
    expect(await arrived).toBe(true);
    expect(h.session.typedArrived()).toBeNull();
    expect(s.sent).toHaveLength(2);
  });

  it("who asks while the answer is still open waits for the same pong", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.sendInput("x");
    const both = [h.session.typedArrived(), h.session.typedArrived()];
    expect(both).not.toContain(null);
    expect(s.sent.filter((f) => f === PING)).toHaveLength(1);
    s.pushText({ t: "pong" });
    expect(await Promise.all(both)).toEqual([true, true]);
    expect(h.session.typedArrived()).toBeNull();
  });

  it("the pong to a ping sent before the input says nothing about it", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    h.session.sendInput("x");
    let told: boolean | null = null;
    void h.session.typedArrived()?.then((ok) => {
      told = ok;
    });
    s.pushText({ t: "pong" });
    await flush();
    expect(told).toBeNull();
    s.pushText({ t: "pong" });
    await flush();
    expect(told).toBe(true);
  });

  it("no pong says no, but not while other frames still come in", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.sendInput("x");
    let told: boolean | null = null;
    void h.session.typedArrived()?.then((ok) => {
      told = ok;
    });
    h.advance(100);
    s.pushBinary(105, "y");
    h.fire(2500);
    await flush();
    expect(told).toBeNull();
    h.fire(2500);
    await flush();
    expect(told).toBe(false);
  });

  it("a connection that went away right after says no; long after, nobody is in doubt any more", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.sendInput("x");
    s.closeFromServer(1006);
    expect(await h.session.typedArrived()).toBe(false);
    expect(h.session.typedArrived()).toBeNull();

    const later = setup();
    const s2 = await goLivePong(later);
    later.session.sendInput("x");
    s2.closeFromServer(1006);
    later.advance(5001);
    expect(later.session.typedArrived()).toBeNull();
  });

  it("a tap that does not answer pings is not asked", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.sendInput("x");
    expect(h.session.typedArrived()).toBeNull();
    expect(s.sent).toHaveLength(1);
  });
});

describe("FUTERMLIVE liveness probe", () => {
  it("a quiet live session probed by a kick, with no pong, reconnects and resumes from applied", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    expect(s.sent).toEqual([PING]);
    h.fire(2500);
    await flush();
    expect(s.closeCodes).toEqual([1000]);
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    const q = new URL(h.urls[1]).searchParams;
    expect(q.get("from")).toBe("105");
    expect(q.get("epoch")).toBe("E1");
    expect(h.session.getState().attempt).toBe(0);
    // A resume, never a re-seed: no reset was queued by the probe.
    expect(h.calls.filter((c) => c[0] === "reset")).toHaveLength(1);
  });

  it("NEGATIVE CONTROL (passes on main): a pong inside the window leaves socket and attempt alone", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    s.pushText({ t: "pong" });
    expect(h.pendingTimer(2500)).toBeUndefined();
    await flush();
    expect(h.sockets).toHaveLength(1);
    expect(h.mintedTickets).toEqual(["tick-1"]);
    expect(s.closeCodes).toEqual([]);
    expect(h.session.getState().attempt).toBe(0);
    expect(h.session.getState().phase).toBe("live");
  });

  it("a frame that lands after the ping makes a late timeout a no-op (no rejoin, no caption)", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    const timer = h.timers.find((t) => t.ms === 2500 && !t.cleared && !t.fired)!;
    h.advance(100);
    s.pushBinary(105, "x");
    // The cancel can lose a race with the timer already queued: run it anyway.
    timer.fired = true;
    timer.fn();
    await flush();
    expect(s.closeCodes).toEqual([]);
    expect(h.sockets).toHaveLength(1);
    expect(h.mintedTickets).toEqual(["tick-1"]);
    expect(h.session.getState().phase).toBe("live");
  });

  it("a tap without the pong capability is never probed and never reconnect-looped", async () => {
    const h = setup();
    const s = await goLive(h);
    h.advance(60_000);
    h.session.kick();
    await flush();
    expect(s.sent).toEqual([]);
    expect(h.pendingTimer(2500)).toBeUndefined();
    expect(h.sockets).toHaveLength(1);
  });

  it("a session heard from within 8 s is not probed", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(5000);
    h.session.kick();
    expect(s.sent).toEqual([]);
    expect(h.pendingTimer(2500)).toBeUndefined();
  });

  it("any frame (not only a pong) inside the window cancels the probe", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    s.pushBinary(105, "x");
    expect(h.pendingTimer(2500)).toBeUndefined();
  });

  it("a probe in flight is not doubled by a second kick", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.advance(12_000);
    h.session.kick();
    h.session.kick();
    expect(s.sent).toEqual([PING]);
  });
});

describe("FUTERMLIVE hidden release", () => {
  it("hidden for 3 minutes closes quietly (1000, no reconnecting caption, no timers)", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.setHidden(true);
    h.fire(180_000);
    expect(s.closeCodes).toEqual([1000]);
    const st = h.session.getState();
    expect(st.phase).toBe("sleeping");
    expect(st.caption).not.toContain("reconnecting");
    s.closeFromServer(1000);
    await flush();
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    expect(h.mintedTickets).toEqual(["tick-1"]);
  });

  it("visible again reopens with exactly one mint and a resume join, no resize, no take-size", async () => {
    const h = setup();
    const s = await goLivePong(h);
    const resizes = h.calls.filter((c) => c[0] === "resize").length;
    h.session.setHidden(true);
    h.fire(180_000);
    s.closeFromServer(1000);
    h.session.setHidden(false);
    h.session.kick();
    await flush();
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    const q = new URL(h.urls[1]).searchParams;
    expect(q.get("from")).toBe("105");
    expect(q.get("epoch")).toBe("E1");
    const s2 = h.sockets[1];
    expect(s2.sent.some((m) => m.includes("takesize"))).toBe(false);
    expect(h.calls.filter((c) => c[0] === "resize")).toHaveLength(resizes);
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, pong: true });
    expect(h.session.getState().phase).toBe("live");
  });

  it("a short hide does nothing", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.setHidden(true);
    expect(h.pendingTimer(180_000)).toBeDefined();
    h.session.setHidden(false);
    expect(h.pendingTimer(180_000)).toBeUndefined();
    expect(s.closeCodes).toEqual([]);
    expect(h.session.getState().phase).toBe("live");
  });

  it("online/pageshow kick while still hidden after the release does not re-mint (M1)", async () => {
    const h = setup();
    const s = await goLivePong(h);
    h.session.setHidden(true);
    h.fire(180_000);
    s.closeFromServer(1000);
    await flush();
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    expect(h.session.getState().phase).toBe("sleeping");
    h.session.setHidden(false);
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(new URL(h.urls[1]).searchParams.get("from")).toBe("105");
  });

  it("a rejoinFull while sleeping waits for the wake and then joins FULL", async () => {
    const h = setup();
    await goLivePong(h);
    h.session.setHidden(true);
    h.fire(180_000);
    h.session.rejoinFull();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    h.session.setHidden(false);
    h.session.kick();
    await flush();
    expect(new URL(h.urls[1]).searchParams.has("from")).toBe(false);
  });
});

describe("FUTERMLIVE refusal captions", () => {
  it("repeated pre-hello closes show 'cannot reach terminal, retrying'", async () => {
    const h = setup();
    h.session.start();
    await flush();
    for (let i = 0; i < 3; i += 1) {
      h.sockets[h.sockets.length - 1].closeFromServer(1006);
      expect(h.session.getState().phase).toBe("reconnecting");
      if (i < 2) expect(h.session.getState().caption).not.toContain("cannot reach terminal");
      const t = h.timers.find((x) => !x.cleared && !x.fired);
      t!.fired = true;
      t!.fn();
      await flush();
    }
    h.sockets[h.sockets.length - 1].closeFromServer(1006);
    expect(h.session.getState().caption).toContain("cannot reach terminal, retrying");
  });

  it("a hello clears the pre-hello failure count", async () => {
    const h = setup();
    h.session.start();
    await flush();
    for (let i = 0; i < 2; i += 1) {
      h.sockets[h.sockets.length - 1].closeFromServer(1006);
      const t = h.timers.find((x) => !x.cleared && !x.fired);
      t!.fired = true;
      t!.fn();
      await flush();
    }
    const s = h.sockets[h.sockets.length - 1];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    s.closeFromServer(1006);
    expect(h.session.getState().caption).not.toContain("cannot reach terminal");
  });

  it("names the close reason in the reconnect caption (idle, slow link, restart)", async () => {
    const cases: Array<[number, string, string]> = [
      [1001, "idle", "idle"],
      [1013, "slow consumer", "slow link"],
      [1012, "service restart", "service restarting"],
    ];
    for (const [code, reason, shown] of cases) {
      const h = setup();
      const s = await goLive(h);
      s.closeFromServer(code, reason);
      const caption = h.session.getState().caption;
      expect(caption, reason).toMatch(/^reconnecting in \d+s/);
      expect(caption, reason).toContain(shown);
    }
  });

  it("a bare 1001 (going away, no reason) is NOT captioned idle: the generic reconnect caption", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1001, "");
    expect(h.session.getState().caption).toBe("reconnecting in 1s");
  });

  it("an unexplained close keeps the plain caption", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1006);
    expect(h.session.getState().caption).toBe("reconnecting in 1s");
  });

  it("an auth-expired mint becomes 'signed out, reload' with no timers until kicked", async () => {
    const h = setup();
    h.setMintError(new TermsApiError(401, "urn:kb:errors:auth-expired", "expired"));
    h.session.start();
    await flush();
    expect(h.session.getState().phase).toBe("expired");
    expect(h.session.getState().caption).toBe("signed out, reload");
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    h.setMintError(null);
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    expect(h.sockets).toHaveLength(1);
  });

  it("a plain 401 and an untyped (edge, HTML) 403 are session-expired; kb's typed 403 stays blocked", async () => {
    const a = setup();
    a.setMintError(new TermsApiError(401, null, "401"));
    a.session.start();
    await flush();
    expect(a.session.getState().phase).toBe("expired");
    const b = setup();
    b.setMintError(new TermsApiError(403, null, "403 Forbidden"));
    b.session.start();
    await flush();
    expect(b.session.getState().phase).toBe("expired");
    const c = setup();
    c.setMintError(new TermsApiError(403, "urn:kb:errors:terminal-intent-required", "Forbidden"));
    c.session.start();
    await flush();
    expect(c.session.getState().phase).toBe("blocked");
  });

  it("an offline mint failure is captioned 'offline' and retried", async () => {
    const h = setup();
    h.setMintError(new TypeError("Failed to fetch"));
    h.session.start();
    await flush();
    const st = h.session.getState();
    expect(st.phase).toBe("reconnecting");
    expect(st.caption).toContain("offline");
    expect(h.timers.some((t) => !t.cleared && !t.fired)).toBe(true);
  });

  it("a mint 404 terminal-not-found after the session was live ends it and keeps the transcript", async () => {
    const h = setup();
    const s = await goLive(h);
    const resets = h.calls.filter((c) => c[0] === "reset").length;
    s.closeFromServer(1006);
    h.setMintError(new TermsApiError(404, "urn:kb:errors:terminal-not-found", "Not Found"));
    h.fire(250);
    await flush();
    expect(h.session.getState().phase).toBe("ended");
    expect(h.session.getState().caption).toBe("ended");
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);
    expect(h.calls.filter((c) => c[0] === "reset")).toHaveLength(resets);
  });
});

// Write batching — payloads that arrive while a batch is in flight reach the
// sink together, in queue order; a step seals the batch.

/** Replace the sink's write with one that completes only when the test says so. */
function holdWrites(h: ReturnType<typeof setup>) {
  const writes: number[][] = [];
  const dones: Array<() => void> = [];
  h.sink.write = (data, done) => {
    writes.push(Array.from(data));
    h.calls.push(["write", Array.from(data)]);
    dones.push(done);
  };
  return { writes, dones };
}

describe("write batching", () => {
  it("payloads arriving during an in-flight write reach the sink as one batch, in order", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    s.pushBinary(105, "a");
    await flush();
    expect(w.writes).toEqual([[97]]);
    s.pushBinary(106, "b");
    s.pushBinary(107, "c");
    s.pushBinary(108, "d");
    await flush();
    // Still in flight: nothing more reached the sink.
    expect(w.writes).toEqual([[97]]);
    w.dones[0]();
    await flush();
    // All three were handed over back-to-back, before any of them completed.
    expect(w.writes).toEqual([[97], [98], [99], [100]]);
    // The batch is in flight until its LAST write completes.
    s.pushBinary(109, "e");
    w.dones[1]();
    w.dones[2]();
    await flush();
    expect(w.writes).toHaveLength(4);
    w.dones[3]();
    await flush();
    expect(w.writes).toEqual([[97], [98], [99], [100], [101]]);
  });

  it("a step between payloads seals the batch and keeps the order", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    h.calls.length = 0;
    s.pushBinary(105, "a");
    await flush();
    s.pushBinary(106, "b");
    s.pushText({ t: "resize", seq: 1, offset: 107, cols: 80, rows: 24 });
    s.pushBinary(107, "c");
    s.pushBinary(108, "d");
    await flush();
    w.dones[0]();
    await flush();
    // Only "b": the resize waits for it, and "c" waits for the resize.
    expect(h.calls).toEqual([["write", [97]], ["write", [98]]]);
    w.dones[1]();
    await flush();
    expect(h.calls).toEqual([
      ["write", [97]],
      ["write", [98]],
      ["resize", 80, 24],
      ["write", [99]],
      ["write", [100]],
    ]);
  });

  it("applied advances by the summed length of the queued payloads, whatever the sink has completed", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    s.pushBinary(105, "a");
    await flush();
    s.pushBinary(106, "bc");
    s.pushBinary(108, "def");
    expect(h.session.getState().applied).toBe(105 + 1 + 2 + 3);
    w.dones[0]();
    await flush();
    w.dones[2]();
    await flush();
    expect(w.writes).toEqual([[97], [98, 99], [100, 101, 102]]);
    expect(h.session.getState().applied).toBe(111);
    // The stream continues exactly behind the batch.
    s.pushBinary(111, "g");
    await flush();
    expect(w.writes.at(-1)).toEqual([103]);
    expect(h.session.getState().gaps).toBe(0);
  });

  it("dispose mid-batch writes nothing more and runs no queued step", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    h.calls.length = 0;
    s.pushBinary(105, "a");
    await flush();
    s.pushBinary(106, "b");
    s.pushText({ t: "resize", seq: 1, offset: 107, cols: 80, rows: 24 });
    s.pushBinary(107, "c");
    h.session.dispose();
    w.dones[0]();
    await flush();
    expect(h.calls).toEqual([["write", [97]]]);
  });

  it("a batch holds at most WRITE_BATCH_MAX_PAYLOADS payloads; the rest follow in the next one", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    s.pushBinary(105, "a");
    await flush();
    const extra = WRITE_BATCH_MAX_PAYLOADS + 6;
    for (let i = 0; i < extra; i += 1) s.pushBinary(106 + i, new Uint8Array([i]));
    w.dones[0]();
    await flush();
    expect(w.writes).toHaveLength(1 + WRITE_BATCH_MAX_PAYLOADS);
    w.dones[WRITE_BATCH_MAX_PAYLOADS]();
    await flush();
    expect(w.writes).toHaveLength(1 + extra);
    expect(w.writes.slice(1).map((x) => x[0])).toEqual(Array.from({ length: extra }, (_, i) => i));
  });

  it("a batch holds at most WRITE_BATCH_MAX_BYTES bytes; a payload over the bound goes alone", async () => {
    const h = setup();
    const s = await goLive(h);
    const sizes: number[] = [];
    const dones: Array<() => void> = [];
    h.sink.write = (data, done) => {
      sizes.push(data.length);
      dones.push(done);
    };
    s.pushBinary(105, "a");
    await flush();
    const third = Math.floor(WRITE_BATCH_MAX_BYTES / 3) + 1024;
    const huge = WRITE_BATCH_MAX_BYTES + 1;
    let off = 106;
    for (const len of [third, third, third, huge, 1]) {
      s.pushBinary(off, new Uint8Array(len));
      off += len;
    }
    dones[0]();
    await flush();
    // Two fit under the bound; the third would cross it.
    expect(sizes).toEqual([1, third, third]);
    dones[2]();
    await flush();
    // The third cannot take the oversized payload along.
    expect(sizes).toEqual([1, third, third, third]);
    dones[3]();
    await flush();
    expect(sizes).toEqual([1, third, third, third, huge]);
    dones[4]();
    await flush();
    expect(sizes).toEqual([1, third, third, third, huge, 1]);
    expect(h.session.getState().applied).toBe(off);
  });

  it("a write that throws in the middle of a batch does not stall the batch or what follows it", async () => {
    const h = setup();
    const s = await goLive(h);
    const w = holdWrites(h);
    const held = h.sink.write.bind(h.sink);
    h.sink.write = (data, done) => {
      if (data[0] === 99) throw new Error("synthetic sink throw");
      held(data, done);
    };
    s.pushBinary(105, "a");
    await flush();
    s.pushBinary(106, "b");
    s.pushBinary(107, "c"); // throws, as the LAST write of its batch
    w.dones[0]();
    await flush();
    s.pushBinary(108, "d");
    await flush();
    expect(w.writes).toEqual([[97], [98], [100]]);
  });
});

// Parked — the terminal is kept but nobody looks at it (`enginePool.ts`).

/** Like goLive, with a tap that can stop sending and a seed that names its newest marker. */
async function goLivePark(h: ReturnType<typeof setup>): Promise<FakeSocket> {
  h.session.start();
  await flush();
  const s = h.sockets[h.sockets.length - 1];
  s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, park: true });
  s.pushText(PROFILE);
  s.pushText({ t: "seed", offset: 105, len: 5, mseq: 7 });
  s.pushBinary(105, "hello");
  await flush();
  return s;
}
const waiting = (h: ReturnType<typeof setup>): FakeTimer[] => h.timers.filter((t) => !t.cleared && !t.fired);

describe("a parked session", () => {
  it("is not reconnected after a server restart, nor by a kick; shown again it resumes from its place", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.setParked(true);
    s.closeFromServer(1012, "service restart");
    await flush();
    expect(h.session.getState().phase).toBe("sleeping");
    expect(waiting(h)).toEqual([]);
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1"]);
    h.session.setParked(false);
    h.session.kick();
    await flush();
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(new URL(h.urls[1]).searchParams.get("from")).toBe("105");
    expect(new URL(h.urls[1]).searchParams.get("epoch")).toBe("E1");
  });

  it("gives up a reconnect that was waiting, and a probe that was out", async () => {
    const h = setup();
    const s = await goLive(h);
    s.closeFromServer(1006);
    expect(h.pendingTimer(250)).toBeDefined();
    h.session.setParked(true);
    expect(h.session.getState().phase).toBe("sleeping");
    expect(waiting(h)).toEqual([]);

    const p = setup();
    const ps = await goLivePong(p);
    p.advance(12_000);
    p.session.kick();
    p.session.setParked(true);
    expect(p.pendingTimer(2500)).toBeUndefined();
    expect(ps.closeCodes).toEqual([]);
  });

  it("can be woken before it is shown; when that fails it sleeps again without a retry", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.setParked(true);
    h.session.release();
    expect(s.closeCodes).toEqual([1000]);
    h.setMintError(new TypeError("Failed to fetch"));
    h.session.kick(true);
    await flush();
    expect(h.session.getState().phase).toBe("sleeping");
    expect(waiting(h)).toEqual([]);
    h.setMintError(null);
    h.session.kick(true);
    await flush();
    expect(h.sockets).toHaveLength(2);
    expect(new URL(h.urls[1]).searchParams.get("from")).toBe("105");
  });

  it("refuses input, over a live socket too", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.setParked(true);
    expect(h.session.sendInput("x")).toBe(false);
    expect(s.sent).toEqual([]);
    h.session.setParked(false);
    expect(h.session.sendInput("x")).toBe(true);
  });

  it("asks a tap that can to stop sending, once, and to go on; another tap is asked nothing", async () => {
    const h = setup();
    const s = await goLivePark(h);
    h.session.setParked(true);
    h.session.setParked(true);
    expect(h.session.isQuiet()).toBe(true);
    h.session.setParked(false);
    expect(s.sent).toEqual(['{"t":"park"}', '{"t":"unpark"}']);
    expect(h.session.isQuiet()).toBe(false);

    const old = setup();
    const os = await goLive(old);
    old.session.setParked(true);
    expect(old.session.isQuiet()).toBe(false);
    old.session.setParked(false);
    expect(os.sent).toEqual([]);
  });

  it("a connection that comes up while it is parked is asked at its hello", async () => {
    const h = setup();
    await goLivePark(h);
    h.session.setParked(true);
    h.session.release();
    h.session.kick(true);
    await flush();
    h.sockets[1].pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, park: true });
    expect(h.sockets[1].sent).toEqual(['{"t":"park"}']);
  });
});

describe("a parked session that is about to be shown", () => {
  const PARK = '{"t":"park"}';
  const UNPARK = '{"t":"unpark"}';
  const HELLO = { t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, pong: true, park: true };
  /** Live over a tap that can park and answers a ping, then parked. */
  async function parked(): Promise<{ h: ReturnType<typeof setup>; s: FakeSocket }> {
    const h = setup();
    const s = await goLivePark(h);
    s.pushText(HELLO);
    h.session.setParked(true);
    expect(s.sent).toEqual([PARK]);
    return { h, s };
  }

  it("goes on at the press, once, and is otherwise parked until it is shown", async () => {
    const { h, s } = await parked();
    h.session.setComing(true);
    h.session.setComing(true);
    expect(s.sent).toEqual([PARK, UNPARK]);
    expect(h.session.isQuiet()).toBe(false);
    expect(h.session.sendInput("x")).toBe(false);
    s.pushBinary(105, "missed");
    expect(h.session.getState().applied).toBe(111);
    h.session.setParked(false);
    expect(s.sent).toEqual([PARK, UNPARK]);
    expect(h.session.sendInput("x")).toBe(true);
    // Shown: a late "not after all" is nothing.
    h.session.setComing(false);
    h.session.setParked(true);
    expect(s.sent.slice(3)).toEqual([PARK]);
    expect(h.mintedTickets).toHaveLength(1);
    expect(h.sockets).toHaveLength(1);
  });

  it("a press that led nowhere: silent again, and the probe it sent is given up", async () => {
    const { h, s } = await parked();
    h.advance(12_000);
    h.session.setComing(true);
    h.session.kick(true);
    expect(s.sent).toEqual([PARK, UNPARK, '{"t":"ping"}']);
    expect(h.pendingTimer(2500)).toBeDefined();
    h.session.setComing(false);
    h.session.setComing(false);
    expect(h.pendingTimer(2500)).toBeUndefined();
    expect(s.sent).toEqual([PARK, UNPARK, '{"t":"ping"}', PARK]);
    expect(h.session.isQuiet()).toBe(true);
    expect(s.closeCodes).toEqual([]);
  });

  it("is not silenced in the middle of a seed: at its end, and not at all when it is shown or pressed again", async () => {
    for (const then of ["nothing", "shown", "pressed"] as const) {
      const { h, s } = await parked();
      h.session.setComing(true);
      s.pushText({ t: "seed", offset: 900, len: 5, mseq: 9, partial: true });
      s.pushBinary(900, "he");
      h.session.setComing(false);
      expect(s.sent).toEqual([PARK, UNPARK]);
      if (then === "shown") h.session.setParked(false);
      if (then === "pressed") h.session.setComing(true);
      s.pushBinary(900, "llo");
      expect(s.sent).toEqual(then === "nothing" ? [PARK, UNPARK, PARK] : [PARK, UNPARK]);
      expect(h.session.isQuiet()).toBe(then === "nothing");
      expect(h.session.getState().applied).toBe(900);
    }
  });

  it("still sleeps when the connection is lost, and one that wakes is asked at its hello as before", async () => {
    const { h, s } = await parked();
    h.session.setComing(true);
    s.closeFromServer(1012, "service restart");
    await flush();
    expect(h.session.getState().phase).toBe("sleeping");
    expect(waiting(h)).toEqual([]);
    expect(h.mintedTickets).toHaveLength(1);
    h.session.setComing(true);
    h.session.kick(true);
    await flush();
    h.sockets[1].pushText(HELLO);
    expect(h.sockets[1].sent).toEqual([PARK]);
    h.session.setComing(false);
    expect(h.sockets[1].sent).toEqual([PARK]);
  });

  it("an older tap is told nothing", async () => {
    const h = setup();
    const s = await goLive(h);
    h.session.setParked(true);
    h.session.setComing(true);
    h.session.setComing(false);
    h.session.setParked(false);
    expect(s.sent).toEqual([]);
  });
});

describe("markers a resume repeats", () => {
  it("the seed's marker cursor rides the first resume", async () => {
    const h = setup();
    const s = await goLivePark(h);
    s.closeFromServer(1006);
    h.fire(250);
    await flush();
    expect(new URL(h.urls[1]).searchParams.get("mseq")).toBe("7");
  });

  it("a grid size whose bytes came ahead of it, on a connection cut between the two, is applied by the resume", async () => {
    const h = setup();
    const s = await goLive(h);
    // A tap that does not stop at a marker: these bytes run past a resize at 107.
    s.pushBinary(105, "abcde");
    s.closeFromServer(1006);
    h.fire(250);
    await flush();
    expect(new URL(h.urls[1]).searchParams.get("from")).toBe("110");
    h.sockets[1].pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    h.calls.length = 0;
    h.sockets[1].pushText({ t: "resize", seq: 1, offset: 50, cols: 60, rows: 20 });
    h.sockets[1].pushText({ t: "resize", seq: 2, offset: 107, cols: 90, rows: 30 });
    await flush();
    expect(h.calls).toEqual([["resize", 90, 30]]);
  });

  it("from a tap whose seed does not say so, old grid sizes from before the seed are skipped, and only those", async () => {
    const sizes: number[] = [];
    const h = setup({ callbacks: { onSizeChanged: (cols) => sizes.push(cols) } });
    const s = await goLive(h);
    s.closeFromServer(1006);
    h.fire(250);
    await flush();
    const s2 = h.sockets[1];
    s2.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    h.calls.length = 0;
    s2.pushText({ t: "resize", seq: 1, offset: 50, cols: 60, rows: 20 });
    s2.pushText({ t: "sizechanged", seq: 2, offset: 104, cols: 60, rows: 20, by: "v" });
    s2.pushText({ t: "resize", seq: 3, offset: 105, cols: 90, rows: 30 });
    s2.pushText({ t: "sizechanged", seq: 4, offset: 105, cols: 90, rows: 30, by: "v" });
    await flush();
    expect(h.calls).toEqual([["resize", 90, 30]]);
    expect(sizes).toEqual([90]);
    // The skipped ones still count as seen.
    s2.closeFromServer(1006);
    h.fire(500);
    await flush();
    expect(new URL(h.urls[2]).searchParams.get("mseq")).toBe("4");
  });

  it("onSeeded follows the last byte of the seed", async () => {
    const seen: string[] = [];
    const h = setup({ callbacks: { onSeeded: () => void seen.push("seeded") } });
    h.sink.reset = () => void seen.push("reset");
    h.sink.write = (_data, done) => {
      seen.push("write");
      done();
    };
    await goLive(h);
    expect(seen).toEqual(["reset", "write", "seeded"]);
  });
});

describe("a short history", () => {
  const HELLO = { t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null };
  const asks = (url: string): Array<string | null> => {
    const q = new URL(url).searchParams;
    return [q.get("from"), q.get("history")];
  };

  function joined(s: FakeSocket, partial: boolean): void {
    s.pushText(HELLO);
    s.pushText(PROFILE);
    s.pushText({ t: "seed", offset: 105, len: 5, ...(partial ? { partial: true } : {}) });
    s.pushBinary(105, "hello");
  }

  /** A new session whose first seed left older lines out. */
  async function short() {
    const seen: string[] = [];
    const h = setup({ callbacks: { onHistory: (x) => seen.push(x) } });
    h.session.start();
    await flush();
    joined(h.sockets[0], true);
    await flush();
    return { h, seen };
  }

  it("is asked for until all of it is fetched; from then on every join asks for all of it", async () => {
    const { h, seen } = await short();
    expect(asks(h.urls[0])).toEqual([null, "2000"]);
    expect(seen).toEqual(["short"]);
    // A resume can end in a full join: that one would be short as well.
    h.sockets[0].closeFromServer(1006);
    h.fire(250);
    await flush();
    expect(asks(h.urls[1])).toEqual(["105", "2000"]);
    h.sockets[1].pushText(HELLO);

    h.session.loadHistory();
    h.session.loadHistory();
    await flush();
    expect(seen).toEqual(["short", "loading"]);
    expect(h.sockets[1].closeCodes).toEqual([1000]);
    expect(h.sockets).toHaveLength(3);
    expect(asks(h.urls[2])).toEqual([null, null]);
    joined(h.sockets[2], false);
    await flush();
    expect(seen).toEqual(["short", "loading", "whole"]);

    // A gap: the next join starts over.
    h.sockets[2].pushBinary(999, "far");
    h.fire(500);
    await flush();
    expect(asks(h.urls[3])).toEqual([null, null]);
  });

  it("changes only once the seed is parsed, after the reader's place is restored", async () => {
    const seen: string[] = [];
    const h = setup({ callbacks: { onSeeded: () => void seen.push("seeded"), onHistory: (x) => void seen.push(x) } });
    let parsed: () => void = () => {};
    h.sink.write = (_data, done) => {
      parsed = done;
    };
    h.session.start();
    await flush();
    joined(h.sockets[0], true);
    await flush();
    expect(seen).toEqual([]);
    parsed();
    await flush();
    expect(seen).toEqual(["seeded", "short"]);
  });

  it("is whole once the program has cleared it: there is nothing left to fetch", async () => {
    const { h, seen } = await short();
    h.session.historyCleared();
    h.session.loadHistory();
    await flush();
    expect(seen).toEqual(["short", "whole"]);
    expect(h.sockets).toHaveLength(1);
    // What was printed since is all in this terminal: a later full join must not cut it.
    h.sockets[0].pushBinary(999, "far");
    h.fire(250);
    await flush();
    expect(asks(h.urls[1])).toEqual([null, null]);
  });

  it("does not stay on its way when the terminal ends before it comes", async () => {
    const { h, seen } = await short();
    h.session.loadHistory();
    await flush();
    h.sockets[1].pushText(HELLO);
    h.sockets[1].pushText({ t: "exit", seq: 1, code: 0, offset: 105 });
    await flush();
    expect(seen).toEqual(["short", "loading", "short"]);
  });
});

describe("compressed frames", () => {
  const HELLO = { t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null };

  /** A session whose compressed frames expand only when the test says so. */
  async function join() {
    const jobs: Array<{ into: Uint8Array; resolve: () => void; reject: (e: Error) => void }> = [];
    const h = setup({
      inflate: (_body, into) => new Promise<void>((resolve, reject) => void jobs.push({ into, resolve, reject })),
    });
    h.session.start();
    await flush();
    const s = h.sockets[0];
    s.pushText(HELLO);
    /** The daemon's form of a frame: top bit of the offset set, payload length, deflate data. */
    const pushDeflated = (offset: number, size: number): void => {
      const frame = new Uint8Array(13);
      frame.set(encodeBinaryFrame(offset, new Uint8Array(0)));
      frame[0] |= 0x80;
      new DataView(frame.buffer).setUint32(8, size);
      s.handlers.onMessageBinary(frame);
    };
    const expand = async (job: number, text: string): Promise<void> => {
      jobs[job].into.set(new TextEncoder().encode(text));
      jobs[job].resolve();
      await flush();
    };
    return { h, s, jobs, pushDeflated, expand };
  }
  const bytes = (text: string): number[] => Array.from(new TextEncoder().encode(text));

  it("nothing overtakes a frame that is still being expanded, the close included", async () => {
    const { h, s, pushDeflated, expand } = await join();
    s.pushText({ t: "seed", offset: 100, len: 5 });
    pushDeflated(100, 5);
    s.pushBinary(100, "live");
    s.pushText({ t: "resize", seq: 1, offset: 104, cols: 90, rows: 20 });
    s.pushBinary(104, "!");
    s.closeFromServer(1012);
    await flush();
    expect(h.calls).toEqual([["reset"]]);
    expect(h.session.getState()).toMatchObject({ phase: "live", applied: 0 });

    await expand(0, "seed.");
    expect(h.calls).toEqual([
      ["reset"], ["write", bytes("seed.")], ["write", bytes("live")], ["resize", 90, 20], ["write", bytes("!")],
    ]);
    // Offsets count plain bytes: the resume asks for what follows the last one.
    expect(h.session.getState()).toMatchObject({ phase: "reconnecting", applied: 105, gaps: 0 });
    h.fire(250);
    await flush();
    expect(h.urls.map((u) => new URL(u).search)).toEqual([
      "?ticket=tick-1&history=2000&deflate=1",
      "?ticket=tick-2&from=105&epoch=E1&mseq=1&deflate=1",
    ]);
  });

  it("each piece of a seed is shown as soon as the ones before it are, whichever expands first", async () => {
    const { h, s, pushDeflated, expand } = await join();
    s.pushText({ t: "seed", offset: 100, len: 6 });
    for (let i = 0; i < 3; i += 1) pushDeflated(100, 2);
    await expand(1, "cd");
    expect(h.calls).toEqual([["reset"]]);
    await expand(0, "ab");
    expect(h.calls).toEqual([["reset"], ["write", bytes("ab")], ["write", bytes("cd")]]);
    await expand(2, "ef");
    expect(h.calls.at(-1)).toEqual(["write", bytes("ef")]);
    expect(h.session.getState().applied).toBe(100);
  });

  it("a frame that does not expand brings a full join that asks for plain frames", async () => {
    const { h, s, jobs, pushDeflated } = await join();
    s.pushText({ t: "seed", offset: 100, len: 6 });
    pushDeflated(100, 6);
    s.pushBinary(100, "live");
    jobs[0].reject(new Error("broken"));
    await flush();
    expect(h.calls).toEqual([["reset"]]);
    expect(h.session.getState()).toMatchObject({ phase: "reconnecting", applied: 0, gaps: 1 });
    expect(s.closeCodes).toEqual([1000]);
    h.fire(250);
    await flush();
    // No seed came whole, so it still asks for the short history.
    expect(new URL(h.urls[1]).search).toBe("?ticket=tick-2&history=2000");
  });

  it("a declared length no frame can have is refused before any room is made for it", async () => {
    const { h, jobs, pushDeflated } = await join();
    pushDeflated(100, 0xffff_ffff);
    expect(jobs).toEqual([]);
    expect(h.session.getState().gaps).toBe(1);
  });
});

describe("more output than the terminal can take", () => {
  const MIB = 1024 * 1024;

  /** A sink that finishes one write per call of `parse`. */
  async function flooded(h: ReturnType<typeof setup>, mebibytes: number) {
    const s = await goLive(h);
    const dones: Array<() => void> = [];
    h.sink.write = (_data, done) => void dones.push(done);
    const chunk = new Uint8Array(MIB);
    for (let i = 0; i < mebibytes; i += 1) {
      s.pushBinary(105 + i * MIB, chunk);
      // The first one is with the terminal, the others wait.
      if (i === 0) await flush();
    }
    const parse = async (n: number): Promise<void> => {
      for (let i = 0; i < n; i += 1) {
        dones.shift()?.();
        await flush();
      }
    };
    return { s, parse };
  }

  it("closes past the bound and resumes where the queue ends, once most of it is parsed", async () => {
    const h = setup();
    const { s, parse } = await flooded(h, 1 + QUEUE_MAX_BYTES / MIB);
    expect(s.closeCodes).toEqual([]);
    s.pushBinary(105 + 33 * MIB, "x");
    expect(s.closeCodes).toEqual([1000]);
    expect(h.session.getState().caption).toContain("catching up");
    await parse(20);
    expect(h.mintedTickets).toEqual(["tick-1"]);
    await parse(14);
    expect(h.mintedTickets).toEqual(["tick-1", "tick-2"]);
    expect(new URL(h.urls[1]).searchParams.get("from")).toBe(String(105 + 33 * MIB + 1));
  });

  it("in a hidden tab, or parked, it waits to be looked at", async () => {
    for (const away of ["setHidden", "setParked"] as const) {
      const h = setup();
      const { s, parse } = await flooded(h, 1 + QUEUE_MAX_BYTES / MIB);
      h.session[away](true);
      s.pushBinary(105 + 33 * MIB, "x");
      expect(s.closeCodes).toEqual([1000]);
      expect(h.session.getState().phase).toBe("sleeping");
      await parse(34);
      expect(h.mintedTickets).toEqual(["tick-1"]);
    }
  });
});

describe("a terminal on screen comes back fast", () => {
  /** Live, then cut, and no ticket is to be had. */
  async function cut(): Promise<ReturnType<typeof setup>> {
    const h = setup();
    const s = await goLive(h);
    h.advance(10_000);
    h.setMintError(new TypeError("Failed to fetch"));
    s.closeFromServer(1006);
    return h;
  }
  /** The pending wait of `ms` passes and its try fails. */
  async function failAfter(h: ReturnType<typeof setup>, ms: number): Promise<void> {
    expect(h.pendingTimer(ms), `a wait of ${ms} ms`).toBeDefined();
    h.advance(ms);
    h.fire(ms);
    await flush();
  }
  const attempt = (h: ReturnType<typeof setup>): number => h.session.getState().attempt;
  const caption = (h: ReturnType<typeof setup>): string => h.session.getState().caption;

  it("waits 1.5 s at most for two minutes, then longer and longer, up to 10 s", async () => {
    const h = await cut();
    for (const ms of [250, 500, 1000, 1500, 1500, 1500]) await failAfter(h, ms);
    h.advance(QUICK_MS);
    await failAfter(h, QUICK_MAX_BACKOFF_MS);
    for (const ms of [3000, 6000, 10_000, 10_000]) await failAfter(h, ms);
  });

  it("once it was live again, the next cut is quick again", async () => {
    const h = await cut();
    for (const ms of [250, 500, 1000]) await failAfter(h, ms);
    h.advance(QUICK_MS);
    await failAfter(h, 1500);
    h.setMintError(null);
    await failAfter(h, 3000);
    const s = h.sockets[h.sockets.length - 1];
    s.pushText({ t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null });
    expect(h.session.getState().phase).toBe("live");
    s.closeFromServer(1006);
    expect(h.pendingTimer(1500)).toBeDefined();
  });

  it.each(["a hidden tab", "another terminal"])("back from %s it is quick again, however long ago the cut was", async (where) => {
    const h = await cut();
    for (const ms of [250, 500, 1000]) await failAfter(h, ms);
    const away = (on: boolean): void => (where === "a hidden tab" ? h.session.setHidden(on) : h.session.setParked(on));
    away(true);
    h.advance(10 * QUICK_MS);
    away(false);
    // The network is not up yet, as after a laptop's sleep.
    h.session.kick(true);
    await flush();
    await failAfter(h, QUICK_MAX_BACKOFF_MS);
    expect(h.pendingTimer(QUICK_MAX_BACKOFF_MS)).toBeDefined();
  });

  it("a nudge tries at once, however many come: one try at a time, one second from start to start", async () => {
    const h = await cut();
    for (let i = 0; i < 20; i += 1) h.session.nudge();
    expect(attempt(h)).toBe(1);
    expect(caption(h)).toBe("reconnecting now");
    await flush();
    // The next one is 500 ms away already.
    for (let i = 0; i < 20; i += 1) h.session.nudge();
    expect(attempt(h)).toBe(1);
    for (const ms of [500, 1000]) await failAfter(h, ms);
    expect(h.pendingTimer(1500)).toBeDefined();
    h.session.nudge();
    h.session.nudge();
    expect(h.pendingTimer(1500)).toBeUndefined();
    expect(attempt(h)).toBe(3);
    await failAfter(h, NUDGE_GAP_MS);
    expect(attempt(h)).toBe(4);
    h.advance(NUDGE_GAP_MS + 200);
    h.session.nudge();
    expect(attempt(h)).toBe(5);
  });

  it("a nudge is nothing for a terminal that is hidden, parked, live or refused", async () => {
    const hidden = await cut();
    hidden.session.setHidden(true);
    hidden.session.nudge();
    expect(attempt(hidden)).toBe(0);

    const parked = await cut();
    parked.session.setParked(true);
    parked.session.nudge();
    expect(parked.session.getState().phase).toBe("sleeping");

    const live = setup();
    const s = await goLive(live);
    live.advance(60_000);
    live.session.nudge();
    expect(live.mintedTickets).toHaveLength(1);
    expect(s.sent).toEqual([]);

    for (const [status, phase] of [[401, "expired"], [403, "expired"]] as const) {
      const h = await cut();
      h.setMintError(new TermsApiError(status, null, "no"));
      h.session.nudge();
      await flush();
      expect(h.session.getState().phase).toBe(phase);
      h.setMintError(null);
      h.advance(60_000);
      h.session.nudge();
      await flush();
      expect(h.session.getState().phase).toBe(phase);
      expect(h.mintedTickets).toHaveLength(1);
    }
  });

  it("the caption counts down to the real next try, and says when it is under way", async () => {
    const h = await cut();
    for (const ms of [250, 500, 1000, 1500]) await failAfter(h, ms);
    h.advance(QUICK_MS);
    await failAfter(h, 1500);
    expect(caption(h)).toBe("reconnecting in 3s (offline)");
    h.advance(1000);
    h.fire(1000);
    expect(caption(h)).toBe("reconnecting in 2s (offline)");
    h.advance(1000);
    h.fire(1000);
    expect(caption(h)).toBe("reconnecting in 1s (offline)");
    // Below a second there is nothing left to count.
    expect(h.pendingTimer(1000)).toBeUndefined();
    h.advance(1000);
    h.fire(3000);
    expect(caption(h)).toBe("reconnecting now (offline)");
  });

  it("nothing counts in a hidden tab, nor after dispose", async () => {
    const h = await cut();
    for (const ms of [250, 500, 1000]) await failAfter(h, ms);
    expect(h.pendingTimer(500)).toBeDefined();
    h.session.dispose();
    expect(h.timers.filter((t) => !t.cleared && !t.fired)).toEqual([]);

    const away = await cut();
    away.session.setHidden(true);
    for (const ms of [250, 500, 1000]) await failAfter(away, ms);
    expect(away.pendingTimer(2000)).toBeDefined();
    expect(away.pendingTimer(1000)).toBeUndefined();
  });
});
