// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { OLDER_MAX_REQUESTS, OPEN_TURNS, WINDOW_TURNS, convTurnsKey, useConvTurns } from "./useConvTurns";
import { conversationKey } from "./useConversation";
import { makeServer, mkTurn, stubView } from "../terminal/convview/convTurnsFixture.testutil";
import type { ConvTurnsValue } from "../terminal/convview/mergeTurns";
import { mkWay } from "../lib/sessionWays.testutil";
import type { Turn } from "../api/generated/Turn";

const SID = "sid-1";
const run = (n: number, sidechain: (i: number) => boolean = () => false): Turn[] =>
  Array.from({ length: n }, (_, i) => mkTurn(i, { sidechain: sidechain(i) }));

function setup() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={qc}>{children}</QueryClientProvider>
  );
  return { qc, wrapper };
}
const val = (qc: QueryClient) => qc.getQueryData<ConvTurnsValue>(convTurnsKey(SID));
const rangeCalls = (calls: string[]) => calls.filter((c) => /turns=\d+\.\.\d+/.test(decodeURIComponent(c)));
const spec = (c: string) => new URL(c, "http://x").searchParams.get("turns");

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useConvTurns", () => {
  it("key is a child of the conversation key", () => {
    expect(convTurnsKey("s")).toEqual([...conversationKey("s"), "turns"]);
    expect(convTurnsKey("s")).toEqual(["sessions", "conversation", "s", "turns"]);
  });

  it("enabled:false fires no request", async () => {
    const srv = makeServer(run(10));
    const f = stubView(srv);
    const { wrapper } = setup();
    renderHook(() => useConvTurns(SID, { enabled: false }), { wrapper });
    await new Promise<void>((r) => setTimeout(r, 10));
    expect(f).not.toHaveBeenCalled();
  });

  it("first load: one request for the SMALL open window with its own capture_gen", async () => {
    const srv = makeServer(run(100), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value?.captureGen).toBe("g1"));
    expect(srv.calls).toHaveLength(1);
    const u = new URL(srv.calls[0], "http://x");
    expect(u.pathname).toBe(`/api/sessions/${SID}/view`);
    expect(u.searchParams.get("fields")).toBe("turns,conversation,lean");
    expect(u.searchParams.get("conv_limit")).toBe("1");
    expect(u.searchParams.get("turns")).toBe(String(OPEN_TURNS));
    expect(OPEN_TURNS).toBeLessThan(WINDOW_TURNS);
    expect(result.current.total).toBe(100);
    expect(result.current.loadedFrom).toBe(100 - OPEN_TURNS);
    expect(result.current.turnsByOrdinal.size).toBe(OPEN_TURNS);
    expect(result.current.turnsByOrdinal.get(99)?.ordinal).toBe(99);
    expect(val(qc)?.windows).toHaveLength(1);
  });

  it("an unchanged probe returns the held value and never refetches turns", async () => {
    const srv = makeServer(run(100), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    const before = val(qc);
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey(SID) });
    });
    expect(srv.calls).toHaveLength(2);
    const probe = new URL(srv.calls[1], "http://x").searchParams;
    expect(probe.get("fields")).toBe("conversation");
    expect(probe.get("conv_gen")).toBe("g1");
    expect(probe.get("turns")).toBeNull();
    expect(val(qc)).toBe(before);
  });

  it("RACE: session.state then session.captured, parent conversation cache still old, the new turn appears", async () => {
    const srv = makeServer(run(50), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.total).toBe(50));

    srv.turns = run(51);
    srv.gen = "g2";
    // The prefix invalidation refreshes the rail's parent query to g2 FIRST; this key
    // still holds g1. A queryFn that probed with the parent's gen would send g2, hear
    // "unchanged" and drop the new turn.
    qc.setQueryData(conversationKey(SID), { kind: "ok", kb: "demo", conversation: { capture_gen: "g2", total: 51 } });
    const callsBefore = srv.calls.length;
    await act(async () => {
      void qc.invalidateQueries({ queryKey: ["sessions", "conversation"] }); // session.state
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation", SID] }); // session.captured
    });
    await waitFor(() => expect(result.current.turnsByOrdinal.has(50)).toBe(true));
    const probes = srv.calls.slice(callsBefore).map((c) => new URL(c, "http://x").searchParams);
    expect(probes.some((q) => q.get("conv_gen") === "g1")).toBe(true);
    expect(probes.some((q) => q.get("conv_gen") === "g2")).toBe(false);
    expect(result.current.total).toBe(51);
    expect(val(qc)?.captureGen).toBe("g2");
    // Older ordinals from the first load are still there (same ids, total grew).
    expect(result.current.turnsByOrdinal.has(50 - OPEN_TURNS)).toBe(true);
  });

  it("a held-gen probe that answers changed falls through to the tail fetch", async () => {
    const srv = makeServer(run(50), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.total).toBe(50));
    srv.turns = run(52);
    srv.gen = "g2";
    await act(async () => {
      await qc.invalidateQueries({ queryKey: convTurnsKey(SID) });
    });
    // The first open asked for the small window; the refetch asked only for the held tail's
    // newest few turns and everything after them (an open-ended ordinal range).
    expect(srv.calls.filter((c) => spec(c) === String(OPEN_TURNS))).toHaveLength(1);
    expect(srv.calls.filter((c) => spec(c) === String(WINDOW_TURNS))).toHaveLength(0);
    expect(rangeCalls(srv.calls).map(spec)).toEqual(["47..4294967295"]);
    await waitFor(() => expect(result.current.total).toBe(52));
  });

  it("a rewind (the ranged refetch finds nothing or other ids) falls back to the full tail window", async () => {
    const srv = makeServer(run(50), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.total).toBe(50));
    // The transcript was cut back to 30 turns: 47..max is empty, so the tail window is asked for.
    srv.turns = run(30);
    srv.gen = "g2";
    await act(async () => {
      await qc.invalidateQueries({ queryKey: convTurnsKey(SID) });
    });
    await waitFor(() => expect(result.current.total).toBe(30));
    expect(rangeCalls(srv.calls).map(spec)).toEqual(["47..4294967295"]);
    expect(srv.calls.filter((c) => spec(c) === String(WINDOW_TURNS))).toHaveLength(1);
    expect(val(qc)?.captureGen).toBe("g2");
    expect(result.current.loadedFrom).toBe(0);
    expect(result.current.turnsByOrdinal.has(49)).toBe(false);
  });

  it("a refetch keeps the identity of the turns that did not change", async () => {
    const srv = makeServer(run(50), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.total).toBe(50));
    const t40 = result.current.turnsByOrdinal.get(40);
    const t49 = result.current.turnsByOrdinal.get(49);
    srv.turns = [...run(49), mkTurn(49, { items: [{ item: "Prose", text: "grown" }] }), mkTurn(50)];
    srv.gen = "g2";
    await act(async () => {
      await qc.invalidateQueries({ queryKey: convTurnsKey(SID) });
    });
    await waitFor(() => expect(result.current.turnsByOrdinal.has(50)).toBe(true));
    expect(result.current.turnsByOrdinal.get(40)).toBe(t40);
    expect(result.current.turnsByOrdinal.get(49)).not.toBe(t49);
  });

  it("a 404 on first load yields an empty value, not an error", async () => {
    const srv = makeServer([]);
    srv.status = 404;
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(result.current.value?.windows).toEqual([]);
    expect(result.current.query.isError).toBe(false);
  });

  it("loadAll issues exactly one turns=all request and fills the start", async () => {
    const srv = makeServer(run(150), "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    const onProgress = vi.fn();
    await act(async () => {
      await result.current.loadAll({ onProgress });
    });
    expect(srv.calls.filter((c) => spec(c) === "all")).toHaveLength(1);
    await waitFor(() => expect(result.current.loadedFrom).toBe(0));
    expect(result.current.turnsByOrdinal.size).toBe(150);
    expect(onProgress).toHaveBeenCalled();
  });

  it("loadThrough fills the gap with contiguous windows, at most 2 in flight, with progress", async () => {
    const srv = makeServer(run(200), "g1");
    srv.delayMs = 5;
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    srv.maxInFlight = 0;
    const onProgress = vi.fn();
    await act(async () => {
      await result.current.loadThrough(0, { onProgress });
    });
    const ranges = rangeCalls(srv.calls).map(spec);
    expect(ranges.sort()).toEqual(["0..27", "108..147", "148..187", "28..67", "68..107"].sort());
    expect(srv.maxInFlight).toBe(2);
    expect(onProgress).toHaveBeenLastCalledWith(5, 5);
    await waitFor(() => expect(result.current.loadedFrom).toBe(0));
    expect(result.current.turnsByOrdinal.size).toBe(200);
  });

  it("loadThrough stops issuing windows once aborted", async () => {
    const srv = makeServer(run(400), "g1");
    srv.delayMs = 5;
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    const ac = new AbortController();
    let err: unknown;
    await act(async () => {
      await result.current
        .loadThrough(0, { signal: ac.signal, onProgress: () => ac.abort() })
        .catch((e) => (err = e));
    });
    expect((err as Error)?.name).toBe("AbortError");
    // 388 turns of gap = 10 windows; abort after the first completes leaves most unissued.
    expect(rangeCalls(srv.calls).length).toBeLessThanOrEqual(3);
  });

  it("loadThrough is a no-op when the ordinal is already held", async () => {
    const srv = makeServer(run(100), "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      await result.current.loadThrough(95);
    });
    expect(srv.calls).toHaveLength(1);
  });
});

describe("useConvTurns: where other sessions part", () => {
  const point = { turn_id: "t-000000000001", origin: false, way: mkWay() };
  it("comes with the turns, and is read again although the capture is the same", async () => {
    const srv = makeServer(run(10), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(result.current.value?.ways).toBeUndefined();
    const turns = result.current.value?.windows;
    srv.ways = [point];
    await act(() => qc.invalidateQueries({ queryKey: convTurnsKey(SID) }));
    await waitFor(() => expect(result.current.value?.ways).toEqual([point]));
    // Only the points are new: no turn is fetched or drawn again.
    expect(srv.calls).toHaveLength(2);
    expect(result.current.value?.windows).toBe(turns);
    const held = result.current.value;
    await act(() => qc.invalidateQueries({ queryKey: convTurnsKey(SID) }));
    expect(result.current.value).toBe(held);
    srv.ways = undefined;
    await act(() => qc.invalidateQueries({ queryKey: convTurnsKey(SID) }));
    await waitFor(() => expect(result.current.value?.ways).toBeUndefined());
  });
});

describe("useConvTurns.loadOlder (visible-count paging)", () => {
  const ninety = (i: number) => i % 10 !== 0; // 90% sidechain

  it("keeps fetching contiguous older windows until 20 more non-sidechain turns, capped at 5 requests", async () => {
    const srv = makeServer(run(400, ninety), "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(result.current.visibleCount).toBe(1);
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls).map(spec)).toEqual(["348..387", "308..347", "268..307", "228..267", "188..227"]);
    expect(rangeCalls(srv.calls)).toHaveLength(OLDER_MAX_REQUESTS);
    // 5 windows x 4 visible each = exactly the 20 gained (on top of the 1 visible at open).
    await waitFor(() => expect(result.current.visibleCount).toBe(21));
    expect(result.current.loadedFrom).toBe(188);
    // Contiguous: a single window.
    expect(result.current.value?.windows).toHaveLength(1);
  });

  it("stops early once enough visible turns arrive (all-visible window = one request)", async () => {
    const srv = makeServer(run(400), "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls)).toHaveLength(1);
    await waitFor(() => expect(result.current.loadedFrom).toBe(348));
  });

  it("stops at the start of the session without exceeding what exists", async () => {
    const srv = makeServer(run(100, ninety), "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls).map(spec)).toEqual(["48..87", "8..47", "0..7"]);
    await waitFor(() => expect(result.current.loadedFrom).toBe(0));
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls)).toHaveLength(3); // nothing left to ask
  });

  it("follows the lowest ordinal held when ordinals are sparse", async () => {
    // 100 turns with even ordinals only (odd ones were rewound away).
    const sparse = Array.from({ length: 100 }, (_, i) => mkTurn(i * 2));
    const srv = makeServer(sparse, "g1");
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(result.current.loadedFrom).toBe(176); // OPEN_TURNS-th from the end
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls).map(spec)[0]).toBe("136..175");
    await waitFor(() => expect(result.current.loadedFrom).toBeLessThanOrEqual(136));
  });

  it("an in-flight refetch does not drop windows a chain committed", async () => {
    const srv = makeServer(run(300), "g1");
    srv.delayMs = 5;
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    srv.turns = run(301);
    srv.gen = "g2";
    await act(async () => {
      const older = result.current.loadOlder();
      const refetch = qc.invalidateQueries({ queryKey: convTurnsKey(SID) });
      await Promise.all([older, refetch]);
    });
    await waitFor(() => expect(val(qc)?.captureGen).toBe("g2"));
    await waitFor(() => expect(result.current.turnsByOrdinal.has(300)).toBe(true));
    await waitFor(() => expect(result.current.loadedFrom).toBeLessThanOrEqual(248));
  });

  it("a page that lands after the capture moved on is not committed", async () => {
    const srv = makeServer(run(300), "g1");
    srv.delayMs = 5;
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      const older = result.current.loadOlder();
      // The tail refetch lands (new gen) while the older page is in flight.
      qc.setQueryData<ConvTurnsValue>(convTurnsKey(SID), { ...val(qc)!, captureGen: "g2" });
      await older;
    });
    expect(val(qc)?.windows).toHaveLength(1);
    expect(result.current.loadedFrom).toBe(288);
  });

  it("a 404 mid-chain aborts instead of recording an empty loaded range", async () => {
    const srv = makeServer(run(300), "g1");
    stubView(srv);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    srv.status = 404;
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(rangeCalls(srv.calls)).toHaveLength(1);
    expect(val(qc)?.windows).toHaveLength(1);
    expect(result.current.loadedFrom).toBe(288);
  });

  it("concurrent loadOlder calls share one chain", async () => {
    const srv = makeServer(run(300), "g1");
    srv.delayMs = 5;
    stubView(srv);
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      await Promise.all([result.current.loadOlder(), result.current.loadOlder()]);
    });
    expect(rangeCalls(srv.calls)).toHaveLength(1);
  });
});

describe("useConvTurns.loadFull (TURNSLIM)", () => {
  const toolTurn = (ordinal: number, result: Record<string, unknown>): Turn =>
    mkTurn(ordinal, { role: "assistant", items: [{ item: "ToolCall", name: "Read", kind: "file", headline: "a", result, unpaired: false, path_for_link: null } as never] });

  it("reads one turn in the FULL shape, replaces the held stub, and shares one request per ordinal", async () => {
    const lean = [mkTurn(0), toolTurn(1, { preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 9 })];
    const full = [mkTurn(0), toolTurn(1, { preview: "p", is_error: false, raw: "nine byte" })];
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request) => {
        const u = new URL(String(input), "http://x");
        calls.push(u.search);
        const f = u.searchParams.get("fields") ?? "";
        const isLean = f.split(",").includes("lean");
        const spec = u.searchParams.get("turns") ?? "";
        const src = isLean ? lean : full;
        const picked = /^\d+\.\.\d+$/.test(spec) ? src.filter((t) => t.ordinal === Number(spec.split("..")[0])) : src;
        const body: Record<string, unknown> = { turns_total: 2, turns_returned: picked.length, turns: picked };
        if (f.includes("conversation")) body.conversation = { capture_gen: "g1", unchanged: false, rows: [] };
        return { ok: true, status: 200, json: async () => body };
      }),
    );
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvTurns(SID, { enabled: true }), { wrapper });
    await waitFor(() => expect(result.current.total).toBe(2));
    const stubItem = result.current.turnsByOrdinal.get(1)?.items[0] as { result: { raw: string } };
    expect(stubItem.result.raw).toBe("");
    calls.length = 0;
    await act(async () => {
      await Promise.all([result.current.loadFull(1), result.current.loadFull(1)]);
    });
    expect(calls).toHaveLength(1);
    const q = new URLSearchParams(calls[0]);
    expect(q.get("fields")).toBe("turns");
    expect(q.get("turns")).toBe("1..1");
    // The query notifies observers on a timer, so the commit reaches the hook one tick later.
    await waitFor(() =>
      expect((result.current.turnsByOrdinal.get(1)?.items[0] as { result: { raw: string } }).result.raw).toBe("nine byte"),
    );
    const now = result.current.turnsByOrdinal.get(1)?.items[0] as { result: { raw: string; raw_truncated?: boolean } };
    expect(now.result.raw).toBe("nine byte");
    expect(now.result.raw_truncated).toBeUndefined();
    // The neighbours kept their identity.
    expect(result.current.turnsByOrdinal.get(0)?.id).toBe(lean[0].id);
  });
});

