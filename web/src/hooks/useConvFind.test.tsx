// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { ConvFind } from "../api/generated/ConvFind";

const findMock = vi.hoisted(() => vi.fn());
vi.mock("../api/sessions", () => ({ fetchConversationFind: findMock }));

import { FIND_DEBOUNCE_MS, convFindKey, normalizeFindQuery, useConvFind } from "./useConvFind";

const block = (q: string, n = 1): ConvFind => ({
  q,
  scope: "all",
  total_matches: n,
  truncated: false,
  matches: [{ n: 3, id: "t-000000000001", field: "answer", excerpt: `…${q}…`, left_behind: false }],
});

let qc: QueryClient;
function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}
type P = { sid: string | undefined; q: string; promptOnly: boolean; enabled: boolean };
function mount(p: P) {
  return renderHook((x: P) => useConvFind(x.sid, x.q, x.promptOnly, x.enabled), { initialProps: p, wrapper });
}
const base: P = { sid: "s1", q: "zebra", promptOnly: false, enabled: true };

beforeEach(() => {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  findMock.mockReset();
  findMock.mockImplementation(async (_sid: string, o: { q: string }) => ({ kind: "ok", find: block(o.q) }));
});
afterEach(() => cleanup());

describe("useConvFind", () => {
  it("normalises the query the way the server reads it", () => {
    expect(normalizeFindQuery("  a \n b\tc ")).toBe("a b c");
    expect(normalizeFindQuery("   ")).toBe("");
  });

  it("is idle and silent when disabled (every turn held), without a session, or for a short query", async () => {
    mount({ ...base, enabled: false });
    mount({ ...base, sid: undefined });
    const short = mount({ ...base, q: " z " });
    const blank = mount({ ...base, q: "" });
    await new Promise((r) => setTimeout(r, FIND_DEBOUNCE_MS + 150));
    expect(findMock).not.toHaveBeenCalled();
    expect(short.result.current.status).toBe("idle");
    expect(blank.result.current.status).toBe("idle");
  });

  it("debounces: typing fast sends ONE request for the final query", async () => {
    const h = mount({ ...base, q: "ze" });
    h.rerender({ ...base, q: "zeb" });
    h.rerender({ ...base, q: "zebra" });
    expect(h.result.current.status).toBe("pending");
    expect(findMock).not.toHaveBeenCalled();
    await waitFor(() => expect(h.result.current.status).toBe("ok"), { timeout: 3000 });
    expect(findMock).toHaveBeenCalledTimes(1);
    const [sid, opts] = findMock.mock.calls[0] as [string, { q: string; promptOnly: boolean; signal: AbortSignal }];
    expect(sid).toBe("s1");
    expect(opts.q).toBe("zebra");
    expect(opts.promptOnly).toBe(false);
    expect(opts.signal).toBeInstanceOf(AbortSignal);
    expect(h.result.current.result).toEqual({ kind: "ok", find: block("zebra") });
  });

  it("Mine only is a different query (prompt scope) with its own key", async () => {
    const h = mount({ ...base, promptOnly: true });
    await waitFor(() => expect(h.result.current.status).toBe("ok"), { timeout: 3000 });
    expect((findMock.mock.calls[0][1] as { promptOnly: boolean }).promptOnly).toBe(true);
    expect(convFindKey("s1", "zebra", true)).not.toEqual(convFindKey("s1", "zebra", false));
    expect(qc.getQueryData(convFindKey("s1", "zebra", true))).toBeDefined();
    expect(qc.getQueryData(convFindKey("s1", "zebra", false))).toBeUndefined();
  });

  it("the newest matches are a different query with its own key; without a word the oldest are asked for", async () => {
    const h = renderHook(({ newest }: { newest?: boolean }) => useConvFind("s1", "zebra", false, true, newest), { initialProps: { newest: true } as { newest?: boolean }, wrapper });
    await waitFor(() => expect(h.result.current.status).toBe("ok"), { timeout: 3000 });
    h.rerender({});
    await waitFor(() => expect(findMock).toHaveBeenCalledTimes(2), { timeout: 3000 });
    expect(findMock.mock.calls.map((c) => (c[1] as { newest: boolean }).newest)).toEqual([true, false]);
  });

  it("a capture refetches it: the key sits under the conversation key the bridge invalidates by prefix", async () => {
    const h = mount(base);
    await waitFor(() => expect(h.result.current.status).toBe("ok"), { timeout: 3000 });
    expect(findMock).toHaveBeenCalledTimes(1);
    expect(convFindKey("s1", "zebra", false).slice(0, 3)).toEqual(["sessions", "conversation", "s1"]);
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation", "s1"] });
    });
    await waitFor(() => expect(findMock).toHaveBeenCalledTimes(2));
    // Another session's capture does not touch it.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation", "other"] });
    });
    expect(findMock).toHaveBeenCalledTimes(2);
  });

  it("is never stale on its own: re-mounting with a cached answer does not refetch", async () => {
    const a = mount(base);
    await waitFor(() => expect(a.result.current.status).toBe("ok"), { timeout: 3000 });
    a.unmount();
    const b = mount(base);
    await waitFor(() => expect(b.result.current.status).toBe("ok"), { timeout: 3000 });
    expect(findMock).toHaveBeenCalledTimes(1);
  });

  it("a superseded request is aborted and its answer is never shown", async () => {
    const signals: AbortSignal[] = [];
    findMock.mockImplementation(
      (_sid: string, o: { q: string; signal: AbortSignal }) =>
        new Promise((resolve, reject) => {
          signals.push(o.signal);
          if (o.q === "aaaa") {
            o.signal.addEventListener("abort", () => reject(new Error("aborted")));
          } else {
            resolve({ kind: "ok", find: block(o.q) });
          }
        }),
    );
    const h = mount({ ...base, q: "aaaa" });
    await waitFor(() => expect(signals).toHaveLength(1), { timeout: 3000 });
    h.rerender({ ...base, q: "bbbb" });
    await waitFor(() => expect(h.result.current.status).toBe("ok"), { timeout: 3000 });
    expect(signals[0].aborted).toBe(true);
    expect(h.result.current.q).toBe("bbbb");
    expect(h.result.current.result).toEqual({ kind: "ok", find: block("bbbb") });
  });

  it("a failed request is an error status, never an empty result", async () => {
    findMock.mockRejectedValue(new Error("boom"));
    const h = mount(base);
    await waitFor(() => expect(h.result.current.status).toBe("error"), { timeout: 3000 });
    expect(h.result.current.result).toBeUndefined();
  });
});
