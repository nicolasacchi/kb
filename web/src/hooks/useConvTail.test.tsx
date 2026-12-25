// @vitest-environment jsdom
// TAILSPA - the live-tail poll: cadence, pauses, the final read and the 60 s backoff. The fetcher is
// faked; every answer is synthetic.

import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({
  calls: [] as Array<{ after: string | null; from: number | undefined; cursor: string | undefined }>,
  reason: null as string | null,
  /** The daemon's answer to one poll; null = the plain answer below. */
  answer: null as ((after: string | null, cursor: string | undefined, signal: AbortSignal | undefined) => unknown) | null,
}));

vi.mock("../api/convTail", () => ({
  fetchConvTail: vi.fn(async (_term: string, after: string | null, from: number | undefined, signal?: AbortSignal, cursor?: string) => {
    fake.calls.push({ after, from, cursor });
    if (fake.answer) return fake.answer(after, cursor, signal);
    if (fake.reason) {
      return { available: false, reason: fake.reason, sessionId: null, turns: [], captureNewestTurnId: null, nextFrom: 0, size: 0, gap: false, asOfUnix: 0, requestedAfter: after };
    }
    return { available: true, sessionId: "sid-1", turns: [], captureNewestTurnId: null, nextFrom: 42, size: 1, gap: false, asOfUnix: 1000, requestedAfter: after };
  }),
}));

import { resetConvTailBackoff, useConvTail, type ConvTailOpts } from "./useConvTail";
import type { TailAnswer, TailTurnWire } from "../api/convTail";

/**
 * A small daemon with the route's own cursor rule: the turns closed since the cursor's count and the
 * open one, or everything when the cursor is not of this window or not for this `after`.
 */
class FakeDaemon {
  window = "w1";
  gen = 0;
  closed: TailTurnWire[] = [];
  open: TailTurnWire | null = null;

  private turn(id: string, text: string, provisional: boolean): TailTurnWire {
    return {
      id,
      ordinal: 0,
      role: "assistant",
      ts: null,
      sidechain: false,
      agent_id: null,
      raw_lines: [],
      items: [{ item: "Prose", text }],
      provisional,
      stable: true,
    };
  }
  write(id: string, text: string): void {
    this.gen += 1;
    this.open = this.turn(id, text, true);
  }
  close(): void {
    if (!this.open) return;
    this.gen += 1;
    this.closed.push({ ...this.open, provisional: false });
    this.open = null;
  }
  /** A rewritten transcript, or another daemon process: the old turns are gone and so is the window. */
  restart(window: string): void {
    this.window = window;
    this.gen = 1;
    this.closed = [];
    this.open = null;
  }
  whole(): TailTurnWire[] {
    return this.open ? [...this.closed, this.open] : [...this.closed];
  }
  answer(after: string | null, cursor?: string): TailAnswer {
    const base = {
      available: true,
      sessionId: "sid-1",
      captureNewestTurnId: null,
      nextFrom: this.gen,
      size: this.gen,
      gap: false,
      asOfUnix: 1000 + this.gen,
      requestedAfter: after,
      cursor: `${this.window}.${this.gen}.${this.closed.length}.${after}`,
    };
    const [window, gen, closed, forAfter] = (cursor ?? "").split(".");
    // The wire is JSON: what arrives never shares an object with an earlier answer.
    const send = (turns: TailTurnWire[]): TailTurnWire[] => JSON.parse(JSON.stringify(turns)) as TailTurnWire[];
    if (window !== this.window || forAfter !== String(after)) return { ...base, turns: send(this.whole()) };
    if (Number(gen) === this.gen) return { ...base, turns: [], part: "unchanged" };
    return { ...base, turns: send(this.whole().slice(Number(closed))), part: "delta" };
  }
}

function setup(initial: ConvTailOpts) {
  const qc = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  const hook = renderHook((o: ConvTailOpts) => useConvTail("term-1", "sid-1", o), { wrapper, initialProps: initial });
  return { qc, ...hook };
}

const ON: ConvTailOpts = { open: true, working: true, ready: true, after: "t-aaaaaaaaaaaa" };

/** One poll and a little more: the query client tells its readers on a timer of its own. */
const POLL = 3_010;

async function advance(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function setVisibility(v: "visible" | "hidden"): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  fake.calls.length = 0;
  fake.reason = null;
  fake.answer = null;
  resetConvTailBackoff();
  setVisibility("visible");
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("useConvTail", () => {
  it("polls every 3 s while the view is open and the session is working, always sending `after`", async () => {
    setup(ON);
    await advance(0);
    expect(fake.calls).toHaveLength(1);
    expect(fake.calls[0].after).toBe("t-aaaaaaaaaaaa");
    await advance(9_000);
    expect(fake.calls.length).toBeGreaterThanOrEqual(4);
    expect(fake.calls.every((c) => c.after === "t-aaaaaaaaaaaa")).toBe(true);
    // `from` is the previous answer's next_from (advisory)
    expect(fake.calls[fake.calls.length - 1].from).toBe(42);
  });

  it("at a page's own pace it polls when the page says so, only while it may, and gives up no read for the next one", async () => {
    const page: { every: number[]; poll: (() => void) | null } = { every: [], poll: null };
    const pace: ConvTailOpts["pace"] = (everyMs, poll) => {
      page.every.push(everyMs);
      page.poll = poll;
      return () => {
        page.poll = null;
      };
    };
    const h = setup({ ...ON, pace });
    await advance(0);
    expect(fake.calls).toHaveLength(1);
    await advance(30_000);
    expect(fake.calls).toHaveLength(1);
    expect(page.every).toEqual([3_000]);
    let aborted = false;
    fake.answer = (_after, _cursor, signal) => new Promise(() => signal?.addEventListener("abort", () => (aborted = true)));
    for (let i = 0; i < 3; i += 1) page.poll?.();
    await advance(10);
    expect(fake.calls).toHaveLength(2);
    expect(aborted).toBe(false);
    h.rerender({ ...ON, pace, open: false });
    expect(page.poll).toBeNull();
  });

  it("does not ask while the session is not working, except one catch-up read for a capture that is behind", async () => {
    setup({ ...ON, working: false });
    await advance(30_000);
    expect(fake.calls).toHaveLength(0);
    setup({ ...ON, working: false, catchUp: true });
    await advance(30_000);
    expect(fake.calls).toHaveLength(1);
  });

  it("does not ask while the view is closed or the capture has not answered", async () => {
    setup({ ...ON, open: false });
    setup({ ...ON, ready: false });
    await advance(10_000);
    expect(fake.calls).toHaveLength(0);
  });

  it("pauses while the tab is hidden and resumes when it is visible again", async () => {
    setVisibility("hidden");
    setup(ON);
    await advance(10_000);
    expect(fake.calls).toHaveLength(0);
    setVisibility("visible");
    await advance(0);
    expect(fake.calls.length).toBeGreaterThanOrEqual(1);
    const n = fake.calls.length;
    setVisibility("hidden");
    await advance(10_000);
    expect(fake.calls).toHaveLength(n);
  });

  it("makes one final read when the agent hands the turn back, then rests", async () => {
    const h = setup(ON);
    await advance(0);
    const before = fake.calls.length;
    h.rerender({ ...ON, working: false });
    await advance(0);
    expect(fake.calls).toHaveLength(before + 1);
    await advance(20_000);
    expect(fake.calls).toHaveLength(before + 1);
  });

  it("a new capture (a new `after`) is read at once", async () => {
    const h = setup({ ...ON, working: false, catchUp: true });
    await advance(0);
    h.rerender({ ...ON, working: false, catchUp: true, after: "t-bbbbbbbbbbbb" });
    await advance(0);
    expect(fake.calls.map((c) => c.after)).toEqual(["t-aaaaaaaaaaaa", "t-bbbbbbbbbbbb"]);
  });

  it("an unavailable answer silences the poll for 60 s, then asks again", async () => {
    fake.reason = "tail-unavailable";
    const h = setup(ON);
    await advance(0);
    expect(fake.calls).toHaveLength(1);
    expect(h.result.current.state).toBe("off");
    await advance(59_000);
    expect(fake.calls).toHaveLength(1);
    await advance(2_000);
    expect(fake.calls).toHaveLength(2);
    // and the next refusal starts another quiet minute
    await advance(30_000);
    expect(fake.calls).toHaveLength(2);
  });

  it("a usable answer is state ok and keeps polling", async () => {
    const h = setup(ON);
    await advance(0);
    expect(h.result.current.state).toBe("ok");
    expect(h.result.current.result?.asOfUnix).toBe(1000);
  });

  it("puts partial answers together into what the whole answer says, for the same bytes", async () => {
    const d = new FakeDaemon();
    fake.answer = (after, cursor) => d.answer(after, cursor);
    d.write("t-1", "a");
    const h = setup(ON);
    await advance(0);
    const shown = () => h.result.current.result?.turns;
    expect(fake.calls[0].cursor).toBeUndefined();
    expect(shown()).toEqual(d.whole());
    const steps: Array<() => void> = [
      () => d.write("t-1", "a and more"),
      () => {
        d.close();
        d.write("t-2", "b");
      },
      () => undefined,
      () => {
        d.close();
        d.write("t-3", "c");
        d.close();
      },
      () => d.write("t-4", "d"),
      // a rewritten transcript, then a daemon that starts again with the same turns
      () => {
        d.restart("w2");
        d.write("t-9", "after the rewrite");
      },
      () => {
        d.restart("w3");
        d.write("t-9", "after the rewrite");
        d.close();
        d.write("t-10", "and on");
      },
    ];
    for (const [i, step] of steps.entries()) {
      step();
      await advance(POLL);
      expect(shown(), `step ${i}`).toEqual(d.whole());
      expect(h.result.current.result?.asOfUnix, `step ${i}`).toBe(1000 + d.gen);
    }
    expect(fake.calls).toHaveLength(steps.length + 1);
    expect(fake.calls.slice(1).every((c) => c.cursor !== undefined)).toBe(true);
  });

  it("an unchanged answer keeps the turns it had, object for object", async () => {
    const d = new FakeDaemon();
    fake.answer = (after, cursor) => d.answer(after, cursor);
    d.write("t-1", "a");
    d.close();
    const h = setup(ON);
    await advance(0);
    const turns = h.result.current.result?.turns;
    await advance(POLL);
    expect(fake.calls).toHaveLength(2);
    expect(h.result.current.result?.turns).toBe(turns);
    d.write("t-2", "b");
    await advance(POLL);
    expect(h.result.current.result?.turns).toHaveLength(2);
    expect(h.result.current.result?.turns[0]).toBe(turns?.[0]);
  });

  it("polls every second only while there are words, and keeps an unchanged text's identity", async () => {
    const d = new FakeDaemon();
    d.write("t-1", "a");
    let text: string | null = null;
    fake.answer = (after, cursor) => ({
      ...d.answer(after, cursor),
      ...(text === null ? {} : { writing: { secs: 5, blocks: [{ kind: "text", text }], cut: false } }),
    });
    const h = setup(ON);
    await advance(0);
    expect(h.result.current.writing).toBeUndefined();
    await advance(2_900);
    expect(fake.calls).toHaveLength(1);
    text = "half ";
    await advance(110);
    expect(fake.calls).toHaveLength(2);
    expect(h.result.current.writing?.blocks[0].text).toBe("half ");
    const { blocks } = h.result.current.writing!;
    await advance(1_010);
    expect(fake.calls).toHaveLength(3);
    expect(h.result.current.writing?.blocks).toBe(blocks);
    text = "half a line ";
    await advance(1_010);
    expect(h.result.current.writing?.blocks[0].text).toBe("half a line ");
    // Out of sight nothing is asked, words or not.
    const n = fake.calls.length;
    setVisibility("hidden");
    await advance(10_000);
    expect(fake.calls).toHaveLength(n);
  });

  it("the words stay until the transcript grew, and go in the answer that brings the message", async () => {
    const d = new FakeDaemon();
    d.write("t-1", "a");
    const writing = { secs: 5, blocks: [{ kind: "text", text: "half " }], cut: false };
    let words = true;
    fake.answer = (after, cursor) => ({ ...d.answer(after, cursor), ...(words ? { writing } : {}) });
    const seen: string[] = [];
    const h = setup(ON);
    const look = async (ms: number): Promise<void> => {
      await advance(ms);
      const r = h.result.current;
      seen.push(`${r.writing?.blocks[0].text ?? "-"}|${r.result?.turns.length}`);
    };
    await look(0);
    // The message ended; the file is read a moment later.
    words = false;
    await look(1_010);
    d.close();
    d.write("t-2", "the whole line");
    await look(1_010);
    expect(seen).toEqual(["half |1", "half |1", "-|2"]);
  });

  it("words of an answer that was given up go by themselves, and those of another session are not shown", async () => {
    const d = new FakeDaemon();
    d.write("t-1", "a");
    const writing = { secs: 5, blocks: [{ kind: "text", text: "half " }], cut: false };
    let over: Record<string, unknown> = { writing };
    fake.answer = (after, cursor) => ({ ...d.answer(after, cursor), ...over });
    const h = setup(ON);
    await advance(0);
    over = {};
    await advance(3_000);
    expect(h.result.current.writing).toBeDefined();
    await advance(2_000);
    expect(h.result.current.writing).toBeUndefined();
    over = { writing, sessionId: "sid-2" };
    await advance(POLL);
    expect(h.result.current.writing).toBeUndefined();
  });

  it("the final read takes the words away with the turn it brings, whatever the daemon still holds", async () => {
    const d = new FakeDaemon();
    d.write("t-1", "a");
    const writing = { secs: 5, blocks: [{ kind: "text", text: "half " }], cut: false };
    fake.answer = (after, cursor) => ({ ...d.answer(after, cursor), writing });
    const h = setup(ON);
    await advance(0);
    d.close();
    d.write("t-2", "the whole line");
    d.close();
    h.rerender({ ...ON, working: false });
    // Not gone before the read that replaces them.
    expect(h.result.current.writing?.blocks[0].text).toBe("half ");
    await advance(10);
    expect(h.result.current.writing).toBeUndefined();
    expect(h.result.current.result?.turns).toHaveLength(2);
  });

  it("a new `after` starts without a cursor", async () => {
    const d = new FakeDaemon();
    fake.answer = (after, cursor) => d.answer(after, cursor);
    d.write("t-1", "a");
    const h = setup(ON);
    await advance(POLL);
    const n = fake.calls.length;
    h.rerender({ ...ON, after: "t-bbbbbbbbbbbb" });
    await advance(0);
    expect(fake.calls[n]).toMatchObject({ after: "t-bbbbbbbbbbbb", cursor: undefined });
    await advance(POLL);
    expect(fake.calls[n + 1].cursor).toContain("t-bbbbbbbbbbbb");
  });

  it("never sends a cursor to a daemon that gave none, and stops when one no longer does", async () => {
    setup(ON);
    await advance(9_000);
    expect(fake.calls.length).toBeGreaterThanOrEqual(3);
    expect(fake.calls.every((c) => c.cursor === undefined)).toBe(true);
    cleanup();

    const d = new FakeDaemon();
    let offers = true;
    fake.answer = (after, cursor) => {
      const { cursor: next, ...rest } = d.answer(after, cursor);
      return offers ? { ...rest, cursor: next } : rest;
    };
    fake.calls.length = 0;
    setup(ON);
    await advance(0);
    offers = false;
    await advance(2 * POLL);
    expect(fake.calls.map((c) => c.cursor !== undefined)).toEqual([false, true, false]);
  });

  it("a poll the final read overtakes neither silences the tail nor drops what is held", async () => {
    const d = new FakeDaemon();
    fake.answer = (after, cursor) => d.answer(after, cursor);
    d.write("t-1", "a");
    const h = setup(ON);
    await advance(0);
    // The next poll hangs until it is given up, which the fetcher reports as "unavailable".
    fake.answer = (after, _cursor, signal) =>
      new Promise((done) => {
        signal?.addEventListener("abort", () => done({ ...d.answer(after), available: false, reason: "tail-unavailable", turns: [], cursor: undefined }));
      });
    await advance(POLL);
    expect(fake.calls).toHaveLength(2);
    fake.answer = (after, cursor) => d.answer(after, cursor);
    d.close();
    h.rerender({ ...ON, working: false });
    await advance(10);
    expect(fake.calls).toHaveLength(3);
    expect(fake.calls[2].cursor).toBeDefined();
    expect(h.result.current.result?.turns).toEqual(d.whole());
    h.rerender(ON);
    await advance(POLL);
    expect(fake.calls.length).toBeGreaterThan(3);
  });

  it("with no query client provider the hook is inert", async () => {
    const h = renderHook(() => useConvTail("term-1", "sid-1", ON));
    await advance(10_000);
    expect(fake.calls).toHaveLength(0);
    expect(h.result.current.state).toBe("off");
  });
});
