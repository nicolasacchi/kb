// @vitest-environment jsdom
//
// The sessions list's own event wiring: a burst of captures costs two list
// reads, collapses the older pages, and touches no other sessions read.
import { act, cleanup, renderHook } from "@testing-library/react";
import { focusManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type EventCb = (payload: Record<string, unknown>) => void;
const h = vi.hoisted(() => ({
  listeners: new Map<string, Set<(payload: Record<string, unknown>) => void>>(),
  resync: new Set<() => void>(),
  page: vi.fn(),
  recollect: vi.fn(),
}));
vi.mock("../api/sse", () => ({
  sse: {
    subscribeEvent: (type: string, fn: EventCb) => {
      const set = h.listeners.get(type) ?? new Set<EventCb>();
      h.listeners.set(type, set);
      set.add(fn);
      return () => set.delete(fn);
    },
    onResync: (fn: () => void) => {
      h.resync.add(fn);
      return () => h.resync.delete(fn);
    },
  },
}));
vi.mock("../api/sessions", async (orig) => ({
  ...(await orig<typeof import("../api/sessions")>()),
  fetchSessionsPage: (...a: unknown[]) => h.page(...a),
  fetchSessionRecollect: (...a: unknown[]) => h.recollect(...a),
}));

import { useSessionRecollect, useSessions } from "./useSessions";

const emit = (type: string) => h.listeners.get(type)?.forEach((fn) => fn({}));

async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function mountList(project?: string) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity, refetchOnWindowFocus: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
  return renderHook(
    () => ({
      list: useSessions(undefined, undefined, true, project),
      deep: useSessionRecollect("a deep query", undefined, true),
    }),
    { wrapper },
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  // Two pages: the first names a cursor, the second ends the list.
  h.page.mockImplementation(async (opts: { cursor?: number }) =>
    opts.cursor === undefined
      ? { sessions: [{ kb: "t", artifact_id: "new" }], next_cursor: 7, next_cursor_id: "new" }
      : { sessions: [{ kb: "t", artifact_id: "old" }] },
  );
  h.recollect.mockResolvedValue({ sessions: [] });
});
afterEach(() => {
  cleanup();
  focusManager.setFocused(undefined);
  vi.clearAllTimers();
  vi.useRealTimers();
  h.listeners.clear();
  h.resync.clear();
});

describe("useSessions on session events", () => {
  // `project` makes the query key a new array on every render: the gate must
  // survive the re-renders its own refetches cause.
  it.each([undefined, "demo"])("twenty captures in one window cost two list reads (project %s)", async (project) => {
    const view = mountList(project);
    await advance(0);
    act(() => view.result.current.list.loadMore());
    await advance(0);
    expect(view.result.current.list.rows).toHaveLength(2);
    h.page.mockClear();
    h.recollect.mockClear();

    for (let i = 0; i < 20; i++) {
      act(() => emit("session.captured"));
      await advance(10);
    }
    await advance(10_000);
    expect(h.page).toHaveBeenCalledTimes(2);
    expect(h.recollect).not.toHaveBeenCalled();
    // Back to the first page, with the newest capture on top.
    expect(view.result.current.list.rows.map((r) => r.artifact_id)).toEqual(["new"]);
  });

  it("a hidden tab reads nothing until it is shown, then once", async () => {
    mountList();
    await advance(0);
    h.page.mockClear();
    focusManager.setFocused(false);
    act(() => emit("session.captured"));
    await advance(5_000);
    act(() => emit("session.deleted"));
    await advance(5_000);
    expect(h.page).not.toHaveBeenCalled();
    act(() => focusManager.setFocused(true));
    await advance(0);
    expect(h.page).toHaveBeenCalledTimes(1);
  });

  it("asking for the next page does not cancel a running refetch", async () => {
    const view = mountList();
    await advance(0);
    let answer: (page: unknown) => void = () => {};
    h.page.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    act(() => emit("session.captured"));
    await advance(0);
    h.page.mockClear();
    act(() => view.result.current.list.loadMore());
    await advance(0);
    expect(h.page).not.toHaveBeenCalled();
    answer({ sessions: [{ kb: "t", artifact_id: "newest" }] });
    await advance(0);
    expect(view.result.current.list.rows.map((r) => r.artifact_id)).toEqual(["newest"]);
  });

  it("a resync refetches the list", async () => {
    mountList();
    await advance(0);
    h.page.mockClear();
    act(() => h.resync.forEach((fn) => fn()));
    await advance(0);
    expect(h.page).toHaveBeenCalledTimes(1);
  });
});
