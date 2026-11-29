// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { ConversationResult } from "../../api/sessions";
import type { ConvRow } from "../../api/generated/ConvRow";

const pageMock = vi.hoisted(() => vi.fn());
vi.mock("../../api/sessions", () => ({
  fetchConversationPage: pageMock,
  fetchConversation: vi.fn(),
}));

import { CAP_MESSAGE_PREFIX, CHANGED_MESSAGE, useConvPaging } from "./useConvPaging";
import { LOAD_ALL_CAP, TOO_MANY_MESSAGE } from "./convPages";
import { mkRow, mkRows, serverWindow } from "./convServer.testkit";

interface Server {
  all: ConvRow[];
  gen: string;
}
let server: Server = { all: [], gen: "g1" };

const newestOf = (all: ConvRow[], gen: string): ConversationResult => ({
  kind: "ok",
  kb: "k",
  conversation: { schema: "conversation/1", unchanged: false, ...serverWindow(all, gen, { limit: 100 }) },
});

let qc = new QueryClient();
function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}

function mount(initial: { sid: string | undefined; newest: ConversationResult | undefined }) {
  return renderHook((p: { sid: string | undefined; newest: ConversationResult | undefined }) => useConvPaging(p.sid, p.newest), {
    initialProps: initial,
    wrapper,
  });
}

beforeEach(() => {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  server = { all: mkRows(300), gen: "g1" };
  pageMock.mockImplementation(async (_sid: string, o: { from: number; limit: number }) => ({
    kind: "ok",
    kb: "k",
    conversation: { schema: "conversation/1", unchanged: false, ...serverWindow(server.all, server.gen, { from: o.from, limit: o.limit }) },
  }));
});
afterEach(() => {
  cleanup();
  pageMock.mockReset();
});

describe("useConvPaging", () => {
  it("starts from the newest window and Load earlier merges the page before it", async () => {
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    expect(result.current.loaded).toBe(100);
    expect(result.current.total).toBe(300);
    expect(result.current.allHeld).toBe(false);
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    expect(result.current.rows.map((r) => r.id)).toEqual(server.all.slice(100).map((r) => r.id));
    expect(result.current.busy).toBeNull();
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(300));
    expect(result.current.allHeld).toBe(true);
  });

  it("a new capture generation that continues the session keeps the older pages", async () => {
    const { result, rerender } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    const more = [...server.all, mkRow(301, 903)];
    rerender({ sid: "s", newest: newestOf(more, "g2") });
    await waitFor(() => expect(result.current.loaded).toBe(201));
    expect(result.current.total).toBe(301);
    expect(result.current.reset).toBe(false);
    expect(result.current.rows[0].id).toBe(server.all[100].id);
  });

  it("a rewound session drops the older pages and raises the reset flag", async () => {
    const { result, rerender } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    const rewound = server.all.map((r, i) => (i >= 250 ? mkRow(7000 + i, r.n) : r));
    rerender({ sid: "s", newest: newestOf(rewound, "g2") });
    await waitFor(() => expect(result.current.reset).toBe(true));
    expect(result.current.loaded).toBe(100);
    expect(result.current.rows.map((r) => r.id)).toEqual(rewound.slice(200).map((r) => r.id));
  });

  it("a shrunk total also resets", async () => {
    const { result, rerender } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    rerender({ sid: "s", newest: newestOf(server.all.slice(0, 299), "g2") });
    await waitFor(() => expect(result.current.reset).toBe(true));
    expect(result.current.loaded).toBe(100);
  });

  it("a successful Load earlier clears the reset flag", async () => {
    const { result, rerender } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    server = { all: server.all.map((r, i) => (i >= 250 ? mkRow(7000 + i, r.n) : r)), gen: "g2" };
    rerender({ sid: "s", newest: newestOf(server.all, "g2") });
    await waitFor(() => expect(result.current.reset).toBe(true));
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    expect(result.current.reset).toBe(false);
  });

  it("a different session starts empty: nothing held leaks across", async () => {
    const { result, rerender } = mount({ sid: "a", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.loaded).toBe(200));
    rerender({ sid: "b", newest: undefined });
    await waitFor(() => expect(result.current.loaded).toBe(0));
    const other = mkRows(5, 7);
    rerender({ sid: "b", newest: newestOf(other, "gb") });
    await waitFor(() => expect(result.current.loaded).toBe(5));
    expect(result.current.rows.map((r) => r.id)).toEqual(other.map((r) => r.id));
  });

  it("an in-flight load that is aborted by a session change is discarded", async () => {
    let release: (v: unknown) => void = () => undefined;
    pageMock.mockImplementationOnce(
      (_sid: string, o: { from: number; limit: number }) =>
        new Promise((res) => {
          release = () =>
            res({
              kind: "ok",
              kb: "k",
              conversation: { schema: "conversation/1", unchanged: false, ...serverWindow(server.all, "g1", { from: o.from, limit: o.limit }) },
            });
        }),
    );
    const { result, rerender } = mount({ sid: "a", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.busy).toBe("earlier"));
    const other = mkRows(4, 7);
    rerender({ sid: "b", newest: newestOf(other, "gb") });
    await waitFor(() => expect(result.current.busy).toBeNull());
    await act(async () => {
      release(null);
      await Promise.resolve();
    });
    expect(result.current.rows.map((r) => r.id)).toEqual(other.map((r) => r.id));
  });

  it("Cancel stops the chain and the result is discarded", async () => {
    let release: (v: unknown) => void = () => undefined;
    pageMock.mockImplementationOnce(
      (_sid: string, o: { from: number; limit: number }) =>
        new Promise((res) => {
          release = () =>
            res({
              kind: "ok",
              kb: "k",
              conversation: { schema: "conversation/1", unchanged: false, ...serverWindow(server.all, "g1", { from: o.from, limit: o.limit }) },
            });
        }),
    );
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.busy).toBe("earlier"));
    act(() => result.current.cancel());
    expect(result.current.busy).toBeNull();
    await act(async () => {
      release(null);
      await Promise.resolve();
    });
    expect(result.current.loaded).toBe(100);
  });

  it("an answer from a newer capture generation than the held one is refused with a caption, nothing merged", async () => {
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    server = { ...server, gen: "g-newer" };
    act(() => result.current.loadEarlier());
    await waitFor(() => expect(result.current.message).toBe(CHANGED_MESSAGE));
    expect(result.current.loaded).toBe(100);
  });

  it("Load all pulls every page; progress ends and nothing is left busy", async () => {
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadAll());
    await waitFor(() => expect(result.current.allHeld).toBe(true), { timeout: 5000 });
    expect(result.current.loaded).toBe(300);
    await waitFor(() => expect(result.current.busy).toBeNull());
    expect(result.current.message).toBeNull();
  });

  it("Load all stops at the cap and says so", async () => {
    server = { all: mkRows(2500), gen: "g1" };
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => result.current.loadAll());
    await waitFor(() => expect(result.current.message).toContain(CAP_MESSAGE_PREFIX), { timeout: 15000 });
    expect(result.current.loaded).toBeGreaterThanOrEqual(LOAD_ALL_CAP);
    expect(result.current.loaded).toBeLessThan(2500);
    expect(result.current.busy).toBeNull();
  });

  it("Jump to first refuses above the cap without fetching", async () => {
    server = { all: mkRows(2500), gen: "g1" };
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    let ok = true;
    await act(async () => {
      ok = await result.current.jumpFirst();
    });
    expect(ok).toBe(false);
    expect(result.current.message).toBe(TOO_MANY_MESSAGE(2500));
    expect(pageMock).not.toHaveBeenCalled();
  });

  it("Jump to first loads everything before the held rows in one commit", async () => {
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    let ok = false;
    await act(async () => {
      ok = await result.current.jumpFirst();
    });
    expect(ok).toBe(true);
    expect(result.current.loaded).toBe(300);
    expect(pageMock).toHaveBeenCalledTimes(1);
  });

  it("Jump to first on a fully held session fetches nothing", async () => {
    const all = mkRows(40);
    const { result } = mount({ sid: "s", newest: newestOf(all, "g1") });
    let ok = false;
    await act(async () => {
      ok = await result.current.jumpFirst();
    });
    expect(ok).toBe(true);
    expect(pageMock).not.toHaveBeenCalled();
  });

  it("only one chain runs at a time", async () => {
    const { result } = mount({ sid: "s", newest: newestOf(server.all, "g1") });
    act(() => {
      result.current.loadEarlier();
      result.current.loadEarlier();
    });
    await waitFor(() => expect(result.current.loaded).toBe(200));
    expect(pageMock).toHaveBeenCalledTimes(1);
  });
});
