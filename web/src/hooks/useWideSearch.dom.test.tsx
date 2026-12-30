// @vitest-environment jsdom
// The wide half of a search is slow, so it is asked when the words have rested or on Enter, never at every letter; and
// what gives no answer is named.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { useWideSearch, WIDE_PAUSE_MS, type WideArgs } from "./useWideSearch";

let asked: URL[];
let answer: (u: URL) => Response;
// A plain object: the body of a real Response is read outside the fake clock.
const json = (body: unknown, status = 200) =>
  ({ ok: status < 400, status, statusText: "", headers: new Headers(), json: async () => body, text: async () => JSON.stringify(body) }) as unknown as Response;
const usual = (u: URL) =>
  u.pathname.endsWith("/recollect")
    ? json({ sessions: [{ session_id: "s1" }] })
    : json({ hits: [{ kb: u.searchParams.get("holds"), id: u.searchParams.get("q") }], ms: 1 });

beforeEach(() => {
  vi.useFakeTimers();
  asked = [];
  answer = usual;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const u = new URL(String(input instanceof Request ? input.url : input), "http://kb.test");
      asked.push(u);
      return answer(u);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const ARGS: WideArgs = { q: "tab", entered: null, documents: true, conversations: true, memories: true, except: "notes", mode: "hybrid", filters: {} };
function start(over: Partial<WideArgs> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return { client, ...renderHook((a: WideArgs) => useWideSearch(a), { wrapper, initialProps: { ...ARGS, ...over } }) };
}
const pass = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
    // An answer is told to the page on the next turn of the clock.
    for (let i = 0; i < 3; i++) await vi.advanceTimersByTimeAsync(0);
  });
const words = () => asked.map((u) => u.searchParams.get("q"));

describe("when it is asked", () => {
  it("the words of an address at once, each kind by itself", async () => {
    const { result } = start();
    expect(result.current.documents.state).toBe("waiting");
    await pass(1);
    const search = asked.filter((u) => u.pathname.endsWith("/api/search")).map((u) => Object.fromEntries(u.searchParams));
    expect(search).toHaveLength(2);
    expect(search[0]).toMatchObject({ scope: "all", holds: "documents,files", except: "notes" });
    expect(search[1]).toMatchObject({ scope: "all", holds: "memory" });
    expect(asked.filter((u) => u.pathname.endsWith("/api/sessions/recollect"))).toHaveLength(1);
    expect(result.current.documents.state).toBe("done");
    expect(result.current.conversations.rows).toHaveLength(1);
  });

  it("while typing: only the words that rested", async () => {
    const { rerender, result } = start();
    await pass(1);
    asked = [];
    for (const q of ["tabl", "table", "tables"]) {
      rerender({ ...ARGS, q });
      await pass(WIDE_PAUSE_MS / 2);
    }
    expect(asked).toEqual([]);
    expect(result.current.documents).toMatchObject({ state: "waiting", rows: [] });
    await pass(WIDE_PAUSE_MS);
    expect(new Set(words())).toEqual(new Set(["tables"]));
    // It was asked when the clock stood still again: the answer needs a turn of its own.
    await pass(1);
    expect(result.current.documents.state).toBe("done");
  });

  it("Enter does not wait", async () => {
    const { rerender } = start();
    await pass(1);
    asked = [];
    rerender({ ...ARGS, q: "tables", entered: "tables" });
    await pass(1);
    expect(new Set(words())).toEqual(new Set(["tables"]));
  });

  it("only the kinds that are shown", async () => {
    const { result } = start({ documents: false, memories: false });
    await pass(1);
    expect(asked.map((u) => u.pathname)).toEqual(["/api/sessions/recollect"]);
    expect(result.current.documents.state).toBe("off");
  });

  it("not again because some document was written meanwhile", async () => {
    const { client } = start();
    await pass(1);
    asked = [];
    await act(async () => void (await client.invalidateQueries({ queryKey: ["search"] })));
    await pass(1);
    expect(asked).toEqual([]);
  });

  it("a longer answer to the same question keeps the rows until it comes; other words do not", async () => {
    const { rerender, result } = start({ filters: { limit: 50 } });
    await pass(1);
    answer = () => new Promise<Response>(() => {}) as unknown as Response;
    rerender({ ...ARGS, filters: { limit: 100 } });
    await pass(1);
    expect(result.current.documents).toMatchObject({ state: "done", rows: [{ id: "tab" }] });
    rerender({ ...ARGS, q: "else", entered: "else", filters: { limit: 100 } });
    await pass(1);
    expect(result.current.documents).toMatchObject({ state: "waiting", rows: [] });
  });
});

describe("what gives no answer", () => {
  it("a corpus that was late is named; one that answered from its words alone is not", async () => {
    answer = (u) =>
      u.pathname.endsWith("/recollect")
        ? json({ sessions: [], degraded: [{ kb: "talks", lane: "recollect", error_class: "timeout" }] })
        : json({ hits: [], ms: 1, degraded: [
            { kb: "slow", lane: "search", error_class: "timeout" },
            { kb: "plain", lane: "search.vector", error_class: "timeout" },
          ] });
    const { result } = start();
    await pass(1);
    expect(result.current.documents.missing).toEqual(["slow"]);
    expect(result.current.conversations.missing).toEqual(["talks"]);
  });

  it("a refused read is a failure, not an empty answer, and can be tried again", async () => {
    answer = () => json({ error: "no" }, 500);
    const { result } = start();
    await pass(1);
    expect([result.current.documents.state, result.current.conversations.state, result.current.memories.state]).toEqual(["failed", "failed", "failed"]);
    // While it is asked again it stays in its place, so what is under it does not go away.
    answer = () => new Promise<Response>((r) => setTimeout(() => r(json({ sessions: [{ session_id: "s1" }] })), 100)) as unknown as Response;
    act(() => result.current.conversations.retry());
    await pass(1);
    expect(result.current.conversations).toMatchObject({ state: "failed", busy: true });
    await pass(100);
    expect(result.current.conversations.state).toBe("done");
  });
});
