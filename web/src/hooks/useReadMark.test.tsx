// @vitest-environment jsdom
//
// The read state of the open document, the mark set by hand, and its undo.
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({ read: vi.fn(), put: vi.fn() }));
vi.mock("../api/reading", () => ({
  fetchReading: (...a: unknown[]) => h.read(...a),
  putReadMark: (...a: unknown[]) => h.put(...a),
}));

import { __resetToasts, peekToasts } from "../lib/toast";
import { recordsReadingKey, shownReadState, useReadMark } from "./useReadMark";
import type { Progress } from "./useReadingProgress";

type Row = { state: string; mark?: string; completion_pct: number };

// A daemon that keeps one document: `null` brings back what was read before.
let row: Row;
const before: Row = { state: "in_progress", completion_pct: 40 };

function mount(live: Progress | null = null, records: boolean | undefined = true) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  if (records !== undefined) qc.setQueryData(recordsReadingKey("docs"), records);
  return renderHook(({ l }) => useReadMark("docs", "a1", l), {
    initialProps: { l: live },
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={qc}>{children}</QueryClientProvider>
    ),
  });
}

async function press(key: string, use?: (e: KeyboardEvent) => void) {
  const onKey = (e: Event) => use?.(e as KeyboardEvent);
  window.addEventListener("keydown", onKey);
  await act(async () => {
    document.body.dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
    );
    await new Promise((r) => setTimeout(r, 5));
  });
  window.removeEventListener("keydown", onKey);
}

beforeEach(() => {
  row = before;
  h.read.mockImplementation(() => Promise.resolve(row));
  h.put.mockImplementation((_kb: string, _id: string, mark: string | null) => {
    row = mark
      ? { state: mark, mark, completion_pct: mark === "read" ? 100 : 0 }
      : before;
    return Promise.resolve({ ...row, pct: 0, max_pct: row.completion_pct });
  });
});
afterEach(() => {
  cleanup();
  __resetToasts();
  vi.clearAllMocks();
});

describe("useReadMark", () => {
  it("marks read, then unread, and Undo brings back the state before", async () => {
    const { result } = mount();
    await waitFor(() => expect(result.current?.state).toBe("in_progress"));
    await act(async () => result.current!.toggle());
    await waitFor(() => expect(result.current?.state).toBe("read"));
    expect(result.current?.mark).toBe("read");

    const undo = peekToasts().at(-1)!.action!;
    expect(undo.label).toBe("Undo");
    await act(async () => undo.onClick());
    await waitFor(() => expect(result.current?.state).toBe("in_progress"));
    expect(result.current?.mark).toBeNull();

    await act(async () => result.current!.toggle());
    await waitFor(() => expect(result.current?.state).toBe("read"));
    await act(async () => result.current!.toggle());
    await waitFor(() => expect(result.current?.state).toBe("unread"));
    // This Undo goes back to the mark by hand, not past it.
    await act(async () => peekToasts().at(-1)!.action!.onClick());
    await waitFor(() => expect(result.current?.state).toBe("read"));
    expect(h.put).toHaveBeenLastCalledWith("docs", "a1", "read");
  });

  it("a refused change says so and leaves the state alone", async () => {
    h.put.mockRejectedValue(new Error("404 Not Found"));
    const { result } = mount();
    await waitFor(() => expect(result.current).not.toBeNull());
    await act(async () => result.current!.toggle());
    expect(peekToasts().map((t) => t.kind)).toEqual(["err"]);
    expect(result.current?.state).toBe("in_progress");
  });

  it("x toggles, except as the letter of a mark or register slot", async () => {
    const { result } = mount();
    await waitFor(() => expect(result.current).not.toBeNull());
    // The slot's own listener takes the key, here after ours has run.
    await press("x", (e) => e.preventDefault());
    expect(h.put).not.toHaveBeenCalled();
    await press("x");
    expect(h.put).toHaveBeenCalledTimes(1);
  });

  it("offers nothing where the corpus records no reading", async () => {
    const { result } = mount(null, false);
    await act(async () => {});
    await press("x");
    expect(result.current).toBeNull();
    expect(h.put).not.toHaveBeenCalled();
  });

  it("offers nothing when the daemon has no answer", async () => {
    h.read.mockResolvedValue(null);
    const { result } = mount();
    await waitFor(() => expect(h.read).toHaveBeenCalled());
    await press("x");
    expect(result.current).toBeNull();
    expect(h.put).not.toHaveBeenCalled();
  });
});

describe("shownReadState", () => {
  it("follows this session's reading, but never past a mark by hand", () => {
    const done = { pct: 100, isDone: true };
    expect(shownReadState({ state: "unread" }, { pct: 5, isDone: false })).toBe("in_progress");
    expect(shownReadState({ state: "in_progress" }, done)).toBe("read");
    expect(shownReadState({ state: "unread", mark: "unread" }, done)).toBe("unread");
  });
});
