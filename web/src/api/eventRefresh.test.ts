import { focusManager, QueryClient, QueryObserver } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BURST_COOLDOWN_MS, invalidateFromEvent, makeBurstGate, makeVisibleRunner } from "./eventRefresh";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  focusManager.setFocused(undefined);
  vi.clearAllTimers();
  vi.useRealTimers();
});

describe("makeBurstGate", () => {
  it("fires at once, then once more for everything inside the window", () => {
    const fire = vi.fn();
    const gate = makeBurstGate(fire);
    for (let i = 0; i < 5; i++) gate("a");
    expect(fire).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(BURST_COOLDOWN_MS);
    expect(fire).toHaveBeenCalledTimes(2);
    vi.advanceTimersByTime(10 * BURST_COOLDOWN_MS);
    expect(fire).toHaveBeenCalledTimes(2);
    gate("a");
    expect(fire).toHaveBeenCalledTimes(3);
  });

  it("keeps the keys apart and reads the cooldown after each call", () => {
    const fired: string[] = [];
    let wait = 5_000;
    const gate = makeBurstGate((key) => fired.push(key), () => wait);
    gate("a");
    gate("b");
    gate("a");
    expect(fired).toEqual(["a", "b"]);
    wait = 100;
    vi.advanceTimersByTime(4_999);
    expect(fired).toEqual(["a", "b"]);
    vi.advanceTimersByTime(1);
    expect(fired).toEqual(["a", "b", "a"]);
    gate("a");
    vi.advanceTimersByTime(100);
    expect(fired).toEqual(["a", "b", "a", "a"]);
  });
});

describe("invalidateFromEvent", () => {
  const client = () => new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });

  function mounted(qc: QueryClient, queryKey: string[]) {
    qc.setQueryData(queryKey, "held");
    const queryFn = vi.fn(async () => "fresh");
    return { queryFn, unmount: new QueryObserver(qc, { queryKey, queryFn }).subscribe(() => {}) };
  }

  it("keeps the deferred entries of two caches apart", async () => {
    const [one, two] = [client(), client()];
    const a = mounted(one, ["a"]);
    const b = mounted(two, ["a"]);
    focusManager.setFocused(false);
    invalidateFromEvent(one, { queryKey: ["a"] });
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(a.queryFn).toHaveBeenCalledTimes(1);
    expect(b.queryFn).not.toHaveBeenCalled();
    a.unmount();
    b.unmount();
  });

  it("honours the caller's predicate for the reads a hidden tab still makes", async () => {
    const qc = client();
    const terms = mounted(qc, ["terms"]);
    const live = mounted(qc, ["sessions", "live"]);
    focusManager.setFocused(false);
    invalidateFromEvent(qc, { predicate: (q) => q.queryKey[0] === "terms" });
    await vi.advanceTimersByTimeAsync(0);
    expect(terms.queryFn).toHaveBeenCalledTimes(1);
    expect(live.queryFn).not.toHaveBeenCalled();
    terms.unmount();
    live.unmount();
  });

  /// A mounted query whose first fetch waits for `answer` or `fail`; later fetches say "after".
  function loading(qc: QueryClient, queryKey: string[]) {
    let answer: (v: string) => void = () => {};
    let fail: (e: Error) => void = () => {};
    const first = new Promise<string>((resolve, reject) => {
      answer = resolve;
      fail = reject;
    });
    const queryFn = vi.fn(async (): Promise<string> => (queryFn.mock.calls.length === 1 ? first : "after"));
    return { queryFn, answer, fail, unmount: new QueryObserver(qc, { queryKey, queryFn }).subscribe(() => {}) };
  }

  it("an event during the first fetch reads once more when that fetch lands", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    invalidateFromEvent(qc, { queryKey: ["a"] });
    invalidateFromEvent(qc, { queryKey: ["a"] });
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(1);
    a.answer("before");
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(2);
    expect(qc.getQueryData(["a"])).toBe("after");
    a.unmount();
  });

  it("a first fetch that fails after an event is tried once more", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    invalidateFromEvent(qc, { queryKey: ["a"] });
    a.fail(new Error("404"));
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(2);
    expect(qc.getQueryData(["a"])).toBe("after");
    a.unmount();
  });

  it("a first fetch that spans the return to the tab is read again when it lands", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    focusManager.setFocused(false);
    invalidateFromEvent(qc, { queryKey: ["a"] });
    focusManager.setFocused(true);
    a.answer("before");
    await vi.advanceTimersByTimeAsync(10);
    expect(qc.getQueryData(["a"])).toBe("after");
    a.unmount();
  });

  it("the second read waits for the tab when it was hidden meanwhile", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    invalidateFromEvent(qc, { queryKey: ["a"] });
    focusManager.setFocused(false);
    a.answer("before");
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(1);
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(2);
    expect(qc.getQueryData(["a"])).toBe("after");
    a.unmount();
  });

  it("a mark-only event does not swallow the refetch of the event after it", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    invalidateFromEvent(qc, { queryKey: ["a"], refetchType: "none" });
    invalidateFromEvent(qc, { queryKey: ["a"] });
    a.answer("before");
    await vi.advanceTimersByTimeAsync(10);
    expect(qc.getQueryData(["a"])).toBe("after");
    a.unmount();
  });

  it("a mark-only event during the first fetch leaves the answer marked stale", async () => {
    const qc = client();
    const a = loading(qc, ["a"]);
    invalidateFromEvent(qc, { queryKey: ["a"], refetchType: "none" });
    a.answer("before");
    await vi.advanceTimersByTimeAsync(10);
    expect(a.queryFn).toHaveBeenCalledTimes(1);
    expect(qc.getQueryState(["a"])?.isInvalidated).toBe(true);
    a.unmount();
  });

  it("a mark-only call is never turned into a fetch by coming back", async () => {
    const qc = client();
    const a = mounted(qc, ["a"]);
    focusManager.setFocused(false);
    invalidateFromEvent(qc, { queryKey: ["a"], refetchType: "none" });
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(a.queryFn).not.toHaveBeenCalled();
    expect(qc.getQueryState(["a"])?.isInvalidated).toBe(true);
    a.unmount();
  });
});

describe("makeVisibleRunner", () => {
  it("runs at once in a visible tab, once on return in a hidden one, never after cancel", () => {
    const run = vi.fn();
    const runner = makeVisibleRunner(run);
    runner.trigger();
    expect(run).toHaveBeenCalledTimes(1);

    focusManager.setFocused(false);
    runner.trigger();
    runner.trigger();
    expect(run).toHaveBeenCalledTimes(1);
    focusManager.setFocused(true);
    expect(run).toHaveBeenCalledTimes(2);

    focusManager.setFocused(false);
    runner.trigger();
    runner.cancel();
    focusManager.setFocused(true);
    expect(run).toHaveBeenCalledTimes(2);
  });
});
