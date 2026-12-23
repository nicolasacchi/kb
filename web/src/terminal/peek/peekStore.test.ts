// TERMUI — peekStore: when a screen read happens, what is kept, what is dropped.
import { beforeEach, describe, expect, it, vi } from "vitest";
import { __resetPeek, loadPeek, peekCached, PEEK_CAP, PEEK_TIMEOUT_MS } from "./peekStore";

type Reply = { text: string; truncated: boolean };

let clock = 0;
const now = () => clock;
const reader = (text: (id: string) => string = (id) => `screen of ${id}`) =>
  vi.fn(async (id: string): Promise<Reply> => ({ text: text(id), truncated: false }));

beforeEach(() => {
  __resetPeek();
  clock = 10_000;
});

describe("loadPeek", () => {
  it("reads once, stores the cleaned tail and the time of the read", async () => {
    const read = reader(() => "$ ls  \nsrc\n\n\n");
    const entry = await loadPeek("a", { now, read });
    expect(entry).toEqual({ lines: ["$ ls", "src"], at: 10_000, error: null });
    expect(peekCached("a")).toBe(entry);
    expect(read).toHaveBeenCalledTimes(1);
    expect(read.mock.calls[0]?.[0]).toBe("a");
  });

  it("a fresh entry is returned without a request; at 2000 ms it is read again", async () => {
    const read = reader();
    const first = await loadPeek("a", { now, read });
    clock += 1999;
    expect(await loadPeek("a", { now, read })).toBe(first);
    expect(read).toHaveBeenCalledTimes(1);
    clock += 1;
    const second = await loadPeek("a", { now, read });
    expect(read).toHaveBeenCalledTimes(2);
    expect(second.at).toBe(12_000);
  });

  it("force reads even when the entry is fresh", async () => {
    const read = reader();
    await loadPeek("a", { now, read });
    await loadPeek("a", { now, read, force: true });
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("concurrent calls for one id share one request; another id gets its own", async () => {
    let release: (r: Reply) => void = () => undefined;
    const read = vi.fn(
      (id: string): Promise<Reply> =>
        id === "a"
          ? new Promise<Reply>((resolve) => {
              release = resolve;
            })
          : Promise.resolve({ text: "other", truncated: false }),
    );
    const p1 = loadPeek("a", { now, read });
    const p2 = loadPeek("a", { now, read, force: true });
    const other = await loadPeek("b", { now, read });
    expect(other.lines).toEqual(["other"]);
    expect(read.mock.calls.map((c) => c[0])).toEqual(["a", "b"]);
    release({ text: "done", truncated: false });
    const [e1, e2] = await Promise.all([p1, p2]);
    expect(e1).toBe(e2);
    expect(e1.lines).toEqual(["done"]);
    // The request is over: a forced call starts a new one.
    await loadPeek("b", { now, read, force: true });
    expect(read).toHaveBeenCalledTimes(3);
  });

  it("a failed read never throws and keeps the last good lines with their time", async () => {
    const read = vi.fn(async (): Promise<Reply> => ({ text: "last good", truncated: false }));
    await loadPeek("a", { now, read });
    read.mockRejectedValueOnce(new Error("503 Service Unavailable"));
    clock += 5000;
    const failed = await loadPeek("a", { now, read });
    expect(failed).toEqual({ lines: ["last good"], at: 10_000, error: "503 Service Unavailable" });
    expect(peekCached("a")).toEqual(failed);
    // The next good read clears the error.
    clock += 5000;
    expect(await loadPeek("a", { now, read })).toEqual({ lines: ["last good"], at: 20_000, error: null });
  });

  it("a first read that fails stores an empty entry and is not retried while fresh", async () => {
    const read = vi.fn(async (): Promise<Reply> => {
      throw new Error("gone");
    });
    expect(await loadPeek("a", { now, read })).toEqual({ lines: [], at: 10_000, error: "gone" });
    clock += 500;
    await loadPeek("a", { now, read });
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("keeps at most 16 terminals and evicts the least recently used", async () => {
    const read = reader();
    for (let i = 0; i < PEEK_CAP; i += 1) await loadPeek(`t${i}`, { now, read });
    // Using t0 again (served from cache) makes t1 the oldest.
    await loadPeek("t0", { now, read });
    await loadPeek("extra", { now, read });
    expect(peekCached("t1")).toBeNull();
    expect(peekCached("t0")).not.toBeNull();
    expect(peekCached("extra")).not.toBeNull();
    const kept = Array.from({ length: PEEK_CAP }, (_, i) => `t${i}`).filter((id) => peekCached(id) !== null);
    expect(kept).toHaveLength(PEEK_CAP - 1);
  });

  it("a read that never settles is aborted after 8 s, stored as a failure, and the next load retries", async () => {
    vi.useFakeTimers();
    try {
      let signal: AbortSignal | undefined;
      const read = vi.fn((_id: string, s?: AbortSignal): Promise<Reply> => {
        signal = s;
        return new Promise<Reply>(() => undefined);
      });
      const first = loadPeek("a", { now, read });
      await vi.advanceTimersByTimeAsync(PEEK_TIMEOUT_MS - 1);
      expect(signal?.aborted).toBe(false);
      // Until the timeout the request is still the shared one.
      expect(loadPeek("a", { now, read, force: true })).toBe(first);
      await vi.advanceTimersByTimeAsync(1);
      expect(signal?.aborted).toBe(true);
      const failed = await first;
      expect(failed).toEqual({ lines: [], at: 10_000, error: "The read timed out" });
      expect(peekCached("a")).toEqual(failed);

      // The in-flight slot is free again: a later load reads anew and succeeds.
      read.mockResolvedValueOnce({ text: "back", truncated: false });
      clock += 5000;
      expect(await loadPeek("a", { now, read })).toEqual({ lines: ["back"], at: 15_000, error: null });
      expect(read).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a timed-out read keeps the last good lines", async () => {
    vi.useFakeTimers();
    try {
      const read = vi.fn(async (): Promise<Reply> => ({ text: "last good", truncated: false }));
      await loadPeek("a", { now, read });
      read.mockImplementationOnce(() => new Promise<Reply>(() => undefined));
      clock += 5000;
      const pending = loadPeek("a", { now, read });
      await vi.advanceTimersByTimeAsync(PEEK_TIMEOUT_MS);
      expect(await pending).toEqual({ lines: ["last good"], at: 10_000, error: "The read timed out" });
    } finally {
      vi.useRealTimers();
    }
  });

  it("a read that answers in time is never aborted", async () => {
    vi.useFakeTimers();
    try {
      let signal: AbortSignal | undefined;
      const read = vi.fn(async (_id: string, s?: AbortSignal): Promise<Reply> => {
        signal = s;
        return { text: "ok", truncated: false };
      });
      const entry = await loadPeek("a", { now, read });
      await vi.advanceTimersByTimeAsync(2 * PEEK_TIMEOUT_MS);
      expect(signal?.aborted).toBe(false);
      expect(peekCached("a")).toBe(entry);
      expect(entry.error).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("peekCached starts no request", () => {
    expect(peekCached("never")).toBeNull();
  });
});
