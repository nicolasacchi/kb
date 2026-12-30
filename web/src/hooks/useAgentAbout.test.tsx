// @vitest-environment jsdom
// AGENTVIEW - the polls of one agent's page: how often, when not, the last read after the end, and what is kept. The
// three fetchers are faked; every answer is synthetic.

import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({
  /** What the next read answers; "throw" = the daemon is in trouble. */
  about: null as unknown,
  /** The `rev` each read named. */
  revs: [] as (string | undefined)[],
  asked: null as unknown,
  askedReads: 0,
  steps: null as unknown,
  stepReads: 0,
  /** Holds the reads of the steps back until it settles. */
  hold: null as Promise<void> | null,
}));
const give = (v: unknown): unknown => {
  if (v === "throw") throw new Error("agent 503");
  return v;
};
vi.mock("../api/agentAbout", () => ({
  fetchAgentAbout: vi.fn(async (_term: string, _agent: string, _run: string | undefined, rev: string | undefined) => {
    fake.revs.push(rev);
    return give(fake.about);
  }),
  fetchAgentAsked: vi.fn(async () => {
    fake.askedReads += 1;
    return give(fake.asked);
  }),
  fetchAgentSteps: vi.fn(async () => {
    fake.stepReads += 1;
    const answer = fake.steps;
    if (fake.hold !== null) await fake.hold;
    return give(answer);
  }),
}));

import { useAgentAbout, useAgentAsked, useAgentSteps, useReadAsked } from "./useAgentAbout";

const A = { termId: "term-1", sid: "sid-1", run: "wf_1", agent: "a1" };
const about = (over: object = {}): object => ({ schema: "kb-agent-about/1", available: true, as_of_unix: 1000, rev: "1-1-0", partial: false, ...over });
const steps = (n: number): object => ({ schema: "kb-agent-steps/1", available: true, as_of_unix: 1000, partial: false, total: n, more: 0, steps: [] });

function wrapper() {
  const qc = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}
/** The query client tells its readers on a timer of its own: a little more than the pace. */
const BIT = 20;
async function advance(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
function setVisibility(v: "visible" | "hidden"): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers();
  Object.assign(fake, { about: about(), revs: [], asked: null, askedReads: 0, steps: steps(1), stepReads: 0, hold: null });
});
afterEach(() => {
  cleanup();
  setVisibility("visible");
  vi.useRealTimers();
});

describe("what one agent was asked, did and gave", () => {
  const hook = (open: boolean, on = true) => renderHook((p: { open: boolean; on: boolean }) => useAgentAbout(A, p.open, p.on), { wrapper: wrapper(), initialProps: { open, on } });

  it("every 3 s while it is open, once more when it no longer is, then never", async () => {
    const { result, rerender } = hook(true);
    expect(result.current.state).toBe("loading");
    await advance(BIT);
    expect(result.current.state).toBe("ready");
    await advance(3000 + BIT);
    await advance(3000 + BIT);
    expect(fake.revs).toHaveLength(3);
    rerender({ open: false, on: true });
    await advance(BIT);
    expect(fake.revs).toHaveLength(4);
    await advance(60_000);
    expect(fake.revs).toHaveLength(4);
  });

  it("an agent that ended long ago is read once", async () => {
    hook(false);
    await advance(60_000);
    expect(fake.revs).toHaveLength(1);
  });

  it("goes on while the log is still being read, without naming a rev: a partial answer grows", async () => {
    fake.about = about({ partial: true });
    hook(false);
    await advance(3000 + 2 * BIT);
    expect(fake.revs).toEqual([undefined, undefined]);
    fake.about = about();
    await advance(3000 + BIT);
    await advance(60_000);
    expect(fake.revs).toHaveLength(3);
  });

  it("names the rev it holds, and an unchanged answer keeps the very same object", async () => {
    const { result } = hook(true);
    await advance(BIT);
    const held = result.current;
    fake.about = { schema: "kb-agent-about/1", available: true, as_of_unix: 1003, rev: "1-1-0", unchanged: true, partial: false };
    await advance(3000 + BIT);
    expect(fake.revs).toEqual([undefined, "1-1-0"]);
    expect(result.current).toBe(held);
  });

  it("is not read while the page is hidden or its page does not show it", async () => {
    const { rerender } = hook(true, false);
    await advance(10_000);
    expect(fake.revs).toHaveLength(0);
    rerender({ open: true, on: true });
    await advance(BIT);
    expect(fake.revs).toHaveLength(1);
    act(() => setVisibility("hidden"));
    await advance(30_000);
    expect(fake.revs).toHaveLength(1);
  });

  it.each(["throw", { schema: "kb-agent-about/1", available: false, reason: "unavailable", as_of_unix: 1000, partial: false }])(
    "a read that fails keeps what was read and is tried again after 10 s, the last one too (%o)",
    async (bad) => {
      const { result, rerender } = hook(true);
      await advance(BIT);
      const held = result.current.about;
      fake.about = bad;
      rerender({ open: false, on: true });
      await advance(BIT);
      expect(result.current).toEqual({ about: held, state: "ready" });
      expect(fake.revs).toHaveLength(2);
      await advance(5000);
      expect(fake.revs).toHaveLength(2);
      fake.about = about({ rev: "2-2-0" });
      await advance(5000 + BIT);
      expect(fake.revs).toHaveLength(3);
      expect(result.current.about?.rev).toBe("2-2-0");
      await advance(60_000);
      expect(fake.revs).toHaveLength(3);
    },
  );

  it("a first read that fails says so and goes on; a daemon without the route is asked no more", async () => {
    fake.about = "throw";
    const one = hook(true);
    await advance(BIT);
    expect(one.result.current.state).toBe("failed");
    await advance(10_000 + BIT);
    expect(fake.revs).toHaveLength(2);
    cleanup();
    fake.revs = [];
    fake.about = null;
    const two = hook(true);
    await advance(60_000);
    expect(two.result.current).toEqual({ about: null, state: "none" });
    expect(fake.revs).toHaveLength(1);
  });
});

describe("the whole request", () => {
  it("is read when it is opened, and then not again; Copy has the same one", async () => {
    fake.asked = { schema: "kb-agent-asked/1", available: true, as_of_unix: 1000, text: "all of it", cut: false };
    const { result, rerender } = renderHook((p: { on: boolean }) => ({ whole: useAgentAsked(A, p.on), read: useReadAsked(A) }), { wrapper: wrapper(), initialProps: { on: false } });
    await advance(5000);
    expect(fake.askedReads).toBe(0);
    rerender({ on: true });
    await advance(BIT);
    expect(result.current.whole).toEqual({ text: "all of it", cut: false, failed: false });
    await expect(result.current.read()).resolves.toBe("all of it");
    await advance(60_000);
    expect(fake.askedReads).toBe(1);
  });
  it("one that is not there is said, and Copy does not get a part of it", async () => {
    const { result } = renderHook(() => ({ whole: useAgentAsked(A, true), read: useReadAsked(A) }), { wrapper: wrapper() });
    await advance(BIT);
    expect(result.current.whole.failed).toBe(true);
    await expect(result.current.read()).rejects.toThrow();
    // It was read too early: the next press finds it.
    fake.asked = { schema: "kb-agent-asked/1", available: true, as_of_unix: 1000, text: "all of it", cut: false };
    await expect(result.current.read()).resolves.toBe("all of it");
  });
});

describe("the steps of a kind", () => {
  it("a rev that comes while they are being read starts a new read: the older answer is not the last word", async () => {
    const { result, rerender } = renderHook((p: { rev: string }) => useAgentSteps(A, "check", p.rev, false), { wrapper: wrapper(), initialProps: { rev: "1" } });
    await advance(BIT);
    let free = (): void => undefined;
    fake.hold = new Promise<void>((done) => {
      free = done;
    });
    rerender({ rev: "2" });
    await advance(BIT);
    fake.steps = steps(3);
    rerender({ rev: "3" });
    await advance(BIT);
    free();
    await advance(BIT);
    expect(fake.stepReads).toBe(3);
    expect(result.current.steps?.total).toBe(3);
  });

  it("opened again they are read again, however short they were closed", async () => {
    const around = wrapper();
    const one = renderHook(() => useAgentSteps(A, "check", "1", false), { wrapper: around });
    await advance(BIT);
    one.unmount();
    fake.steps = steps(2);
    const two = renderHook(() => useAgentSteps(A, "check", "2", false), { wrapper: around });
    await advance(BIT);
    expect(two.result.current.steps?.total).toBe(2);
  });

  it("are read once, again when the rev moved, and the held ones stay until then", async () => {
    const { result, rerender } = renderHook((p: { rev: string }) => useAgentSteps(A, "check", p.rev, false), { wrapper: wrapper(), initialProps: { rev: "1" } });
    await advance(BIT);
    await advance(60_000);
    expect(fake.stepReads).toBe(1);
    expect(result.current.steps?.total).toBe(1);
    fake.steps = "throw";
    rerender({ rev: "2" });
    await advance(BIT);
    expect(fake.stepReads).toBe(2);
    expect(result.current).toMatchObject({ steps: { total: 1 }, failed: false });
    fake.steps = steps(2);
    await advance(10_000 + BIT);
    expect(result.current.steps?.total).toBe(2);
  });
});
