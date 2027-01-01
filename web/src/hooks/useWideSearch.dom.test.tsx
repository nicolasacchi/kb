// @vitest-environment jsdom
// The wide half of a search is slow, so it is asked when the words have rested or on Enter, never at every letter; and
// what gives no answer is named.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { pastedKind } from "../lib/foundRef";
import { searchAsks } from "../test/searchAsks";
import { useWideSearch, WIDE_PAUSE_MS, type WideArgs } from "./useWideSearch";

type Sent = { method: string; path: string; query: Record<string, string>; body?: Record<string, unknown>; intent: string | null };
let asked: URL[];
let sent: Sent[];
let answer: (u: URL) => Response;
// A plain object: the body of a real Response is read outside the fake clock.
const json = (body: unknown, status = 200) =>
  ({ ok: status < 400, status, statusText: "", headers: new Headers(), json: async () => body, text: async () => JSON.stringify(body) }) as unknown as Response;
const talks = (more: object = {}) => json({ schema: "x", sessions: [{ session_id: "s1" }], unread: [], runs: [], about: [], more: false, partial: false, degraded: [], ...more });
const posts = (more: object = {}) => json({ posts: [{ board: "garden", seq: 7 }], some: [], more: false, boards: 1, unreadable: [], late: [], ms: 1, ...more });
const things = (more: object = {}) => json({ hits: [], more: false, not_asked: [], degraded: [], ...more });
const usual = (u: URL) => {
  if (u.pathname.endsWith("/api/sessions/find")) return talks();
  if (u.pathname.endsWith("/api/slates-search")) return posts();
  if (u.pathname.endsWith("/api/lookup")) return things();
  return json({ hits: [{ kb: u.searchParams.get("holds"), id: u.searchParams.get("q") }], ms: 1 });
};

beforeEach(() => {
  vi.useFakeTimers();
  asked = [];
  sent = [];
  answer = usual;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const u = new URL(String(input instanceof Request ? input.url : input), "http://kb.test");
      asked.push(u);
      sent.push({
        method: init?.method ?? "GET",
        path: u.pathname,
        query: Object.fromEntries(u.searchParams),
        body: typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : undefined,
        intent: new Headers(init?.headers).get("X-Kb-Intent"),
      });
      return answer(u);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const ARGS: WideArgs = {
  q: "tab",
  entered: null,
  reference: false,
  documents: true,
  conversations: true,
  memories: true,
  boards: true,
  terminals: false,
  except: "notes",
  mode: "hybrid",
  filters: {},
};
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
const words = () => sent.map((r) => r.query.q ?? r.body?.text);
const clear = () => {
  asked = [];
  sent = [];
};

describe("when it is asked", () => {
  it("the words of an address at once, each kind by itself", async () => {
    const { result } = start();
    expect(result.current.documents.state).toBe("waiting");
    await pass(1);
    const search = asked.filter((u) => u.pathname.endsWith("/api/search")).map((u) => Object.fromEntries(u.searchParams));
    expect(search).toHaveLength(2);
    expect(search[0]).toMatchObject({ scope: "all", holds: "documents,files", except: "notes" });
    expect(search[1]).toMatchObject({ scope: "all", holds: "memory" });
    // The words of these two are in the body: a proxy writes addresses to its log.
    expect(sent.filter((r) => r.method === "POST").map((r) => [r.path, r.query, r.body?.text])).toEqual([
      ["/api/sessions/find", {}, "tab"],
      ["/api/slates-search", {}, "tab"],
    ]);
    expect(result.current.documents.state).toBe("done");
    expect(result.current.conversations.rows).toHaveLength(1);
  });

  it("while typing: only the words that rested", async () => {
    const { rerender, result } = start();
    await pass(1);
    clear();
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
    clear();
    rerender({ ...ARGS, q: "tables", entered: "tables" });
    await pass(1);
    expect(new Set(words())).toEqual(new Set(["tables"]));
  });

  it("only the kinds that are shown", async () => {
    const { result } = start({ documents: false, memories: false, boards: false });
    await pass(1);
    expect(asked.map((u) => u.pathname)).toEqual(["/api/sessions/find"]);
    expect(result.current.documents.state).toBe("off");
  });

  it("not again because some document was written meanwhile", async () => {
    const { client } = start();
    await pass(1);
    clear();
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
      u.pathname.endsWith("/find")
        ? talks({ degraded: [{ kb: "talks", lane: "words", error_class: "timeout" }, { kb: "talks", lane: "said", error_class: "timeout" }] })
        : u.pathname.endsWith("/slates-search")
        ? posts()
        : json({ hits: [], ms: 1, degraded: [
            { kb: "slow", lane: "search", error_class: "timeout" },
            { kb: "plain", lane: "search.vector", error_class: "timeout" },
          ] });
    const { result } = start();
    await pass(1);
    expect(result.current.documents.missing).toEqual(["slow"]);
    expect(result.current.conversations.missing).toEqual(["talks", "the middle of long conversations"]);
  });

  it("the late search by meaning is no missing corpus, and an unread conversation is a row that says so itself", async () => {
    answer = (u) =>
      u.pathname.endsWith("/find")
        ? talks({ unread: [{ session_id: "s2" }], runs: [{ session_id: "r1" }], about: [{ session_id: "s3" }], degraded: [{ kb: "talks", lane: "recollect", error_class: "timeout" }] })
        : usual(u);
    const { result } = start();
    await pass(1);
    expect(result.current.conversations).toMatchObject({ missing: [], nearLate: true, rows: [{ session_id: "s1" }, { session_id: "s2" }], near: [{ session_id: "s3" }], runs: [{ session_id: "r1" }] });
  });

  it("a board that cannot be read, and one that was late, are named", async () => {
    answer = (u) => (u.pathname.endsWith("/slates-search") ? posts({ unreadable: [{ board: "attic" }], late: ["cellar"] }) : usual(u));
    const { result } = start();
    await pass(1);
    expect(result.current.boards.missing).toEqual(["attic", "cellar"]);
  });

  it("a refused read is a failure, not an empty answer, and can be tried again", async () => {
    answer = () => json({ error: "no" }, 500);
    const { result } = start();
    await pass(1);
    expect([result.current.documents.state, result.current.conversations.state, result.current.memories.state]).toEqual(["failed", "failed", "failed"]);
    // While it is asked again it stays in its place, so what is under it does not go away.
    answer = () => new Promise<Response>((r) => setTimeout(() => r(talks()), 100)) as unknown as Response;
    act(() => result.current.conversations.retry());
    await pass(1);
    expect(result.current.conversations).toMatchObject({ state: "failed", busy: true });
    await pass(100);
    expect(result.current.conversations.state).toBe("done");
  });
});

describe("a pasted text", () => {
  const doc = { kind: "document", ref: "notes/3f2a9c01b7de", id: "3f2a9c01b7de", kb: "notes", title: "The shed" };

  it("a document gets the address of its page; one whose place is not known is said to be missing", async () => {
    let known = true;
    answer = (u) => {
      if (u.pathname.endsWith("/api/lookup")) return things({ hits: [doc] });
      if (u.pathname.includes("3f2a9c01b7de")) return known ? json({ id: doc.id, source_relative: "plans/shed.html" }) : json({}, 500);
      return usual(u);
    };
    const { result } = start({ reference: true, q: "3f2a9c01b7de" });
    await pass(1);
    expect(result.current.reference).toMatchObject({ rows: [{ thing: { id: doc.id }, path: "plans/shed.html" }], missing: [] });
    known = false;
    await act(async () => result.current.reference.retry());
    await pass(1);
    expect(result.current.reference).toMatchObject({ rows: [], missing: ["notes"] });
  });

  it("only who may use terminals asks whether one is open", async () => {
    for (const terminals of [false, true]) {
      clear();
      start({ reference: true, terminals });
      await pass(1);
      expect(sent.find((r) => r.path === "/api/lookup")?.intent).toBe(terminals ? "terminal" : null);
      cleanup();
    }
  });
});

describe("the requests that the command asks too", () => {
  // The command's alone: `also`, a tool, and a choice for every kind at once or for documents, which have a filter of
  // their own here.
  const mine = searchAsks.asks.filter(({ asked: a }) => {
    const chosen = a.project !== undefined || a.since_unix !== undefined;
    return !a.also && !a.tool && !(chosen && (a.kind === "all" || a.kind === "documents"));
  });
  const plain = (o: Record<string, unknown> | undefined) =>
    Object.fromEntries(Object.entries(o ?? {}).filter(([k]) => !searchAsks.own.includes(k)));
  it("there are some", () => expect(mine.length).toBeGreaterThan(5));

  it.each(mine.map((a) => [a.name, a] as const))("%s", async (_name, { asked: a, requests }) => {
    const on = (kind: string) => a.kind === "all" || a.kind === kind;
    const period = { since_unix: a.since_unix, until_unix: a.until_unix };
    start({
      q: a.text,
      reference: pastedKind(a.text) !== null,
      documents: on("documents"),
      conversations: on("conversations"),
      memories: on("memories"),
      boards: on("boards"),
      talks: a.kind === "conversations" ? { project: a.project, ...period } : undefined,
      kept: a.kind === "memories" ? { project: a.project, ...period } : undefined,
      posts: a.kind === "boards" ? { board: a.project, ...period } : undefined,
    });
    await pass(1);
    const line = (r: { method: string; path: string; query?: Record<string, unknown>; body?: Record<string, unknown> }) =>
      JSON.stringify([r.method, r.path, Object.entries(plain(r.query)).sort(), Object.entries(plain(r.body)).sort()]);
    expect(sent.map(line).sort()).toEqual(requests.map(line).sort());
  });
});
