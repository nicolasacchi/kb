// @vitest-environment jsdom
// TAILSPA - the live-tail poll: cadence, pauses, the final read and the 60 s backoff. The fetcher is
// faked; every answer is synthetic.

import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({ calls: [] as Array<{ after: string | null; from: number | undefined }>, reason: null as string | null }));

vi.mock("../api/convTail", () => ({
  fetchConvTail: vi.fn(async (_term: string, after: string | null, from: number | undefined) => {
    fake.calls.push({ after, from });
    if (fake.reason) {
      return { available: false, reason: fake.reason, sessionId: null, turns: [], captureNewestTurnId: null, nextFrom: 0, size: 0, gap: false, asOfUnix: 0, requestedAfter: after };
    }
    return { available: true, sessionId: "sid-1", turns: [], captureNewestTurnId: null, nextFrom: 42, size: 1, gap: false, asOfUnix: 1000, requestedAfter: after };
  }),
}));

import { resetConvTailBackoff, useConvTail, type ConvTailOpts } from "./useConvTail";

function setup(initial: ConvTailOpts) {
  const qc = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  const hook = renderHook((o: ConvTailOpts) => useConvTail("term-1", "sid-1", o), { wrapper, initialProps: initial });
  return { qc, ...hook };
}

const ON: ConvTailOpts = { open: true, working: true, ready: true, after: "t-aaaaaaaaaaaa" };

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

  it("with no query client provider the hook is inert", async () => {
    const h = renderHook(() => useConvTail("term-1", "sid-1", ON));
    await advance(10_000);
    expect(fake.calls).toHaveLength(0);
    expect(h.result.current.state).toBe("off");
  });
});
