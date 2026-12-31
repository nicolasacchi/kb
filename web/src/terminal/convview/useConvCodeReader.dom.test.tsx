// @vitest-environment jsdom
// CONVREADER - the Conversation view's code reader comes from data kb already serves: the session
// card's corpus, that corpus's code_url and declared code_repos off the shared kbs query, and the
// commit list. No request goes anywhere else, kb-code included.

import type { ReactNode } from "react";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CommitOut } from "../../api/generated/CommitOut";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { MISS_COMMITTED_UNKNOWN, MISS_NOT_COMMITTED } from "./codeReaderRoots";
import { REASON_KBS_ERROR, REASON_NO_CODE_REPOS, REASON_NO_CODE_URL, REASON_NO_CORPUS, useConvCodeReader } from "./useConvCodeReader";

const SID = "abcdef01-2345-6789-abcd-ef0123456789";
const FULL = "abcdef1234567890abcdef1234567890abcdef12";
const COMMITS: CommitOut[] = [{ kind: "commit", sha: FULL.slice(0, 7), sha_full: FULL, repo_root: "/work/example", resolved: true, trailers: [] }];

interface Net {
  /** The answers of `/copies` and `/changes`; a 404 without them. */
  copies?: unknown;
  changes?: (copy: string | null) => unknown;
  kb: string;
  kbs: unknown[] | "error";
}

function stubFetch(net: Net) {
  const fn = vi.fn(async (url: unknown) => {
    const u = String(url);
    if (u.includes("/card")) return new Response(JSON.stringify({ schema: "kb-session-card/1", session_id: SID, kb: net.kb }), { status: 200 });
    if (u.includes("/api/kbs")) {
      return net.kbs === "error" ? new Response("boom", { status: 500 }) : new Response(JSON.stringify(net.kbs), { status: 200 });
    }
    if (u.endsWith("/api/terms/t1/copies") && net.copies !== undefined) return new Response(JSON.stringify(net.copies), { status: 200 });
    if (u.includes("/api/terms/t1/changes?") && net.changes !== undefined) {
      const a = net.changes(new URL(u, "http://kb.test").searchParams.get("copy"));
      return a === null ? new Response("boom", { status: 502 }) : new Response(JSON.stringify(a), { status: 200 });
    }
    return new Response("not expected", { status: 404 });
  });
  vi.stubGlobal("fetch", fn);
  return fn;
}

function wrapper() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}

const kbRow = (over: Record<string, unknown>) => ({ name: "sess", path: "/x", doc_count: 1, last_index_at: null, memory_scope: null, default_search_category: null, code_url: null, embedding_model: null, ...over });

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useConvCodeReader", () => {
  it("a corpus with code_url and a code_repos map yields a reader that resolves declared roots", async () => {
    const fetchFn = stubFetch({ kb: "sess", kbs: [kbRow({ code_url: "https://code.example", code_repos: { "/work/example": "example" } })] });
    const { result } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reader).toBeDefined());
    expect(result.current.reason).toBeUndefined();
    expect(result.current.reader!.repoFor("/work/example/src/a.rs")).toEqual({ repo: "example", rel: "src/a.rs" });
    expect(result.current.reader!.commitRepo!(FULL)).toBe("example");
    // Only the session card and the kbs list were requested: nothing to kb-code.
    const urls = fetchFn.mock.calls.map((c) => String(c[0]));
    expect(urls.length).toBeGreaterThan(0);
    for (const u of urls) expect(/\/api\/kbs|\/api\/sessions\/[^/]+\/card/.test(u), u).toBe(true);
    expect(urls.some((u) => u.includes("code.example"))).toBe(false);
  });

  it("no code_url: no reader, and the reason names code_url", async () => {
    stubFetch({ kb: "sess", kbs: [kbRow({ code_repos: { "/work/example": "example" } })] });
    const { result } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reason).toBe(REASON_NO_CODE_URL));
    expect(result.current.reader).toBeUndefined();
  });

  it("an empty or absent map: no reader, and the reason names code_repos", async () => {
    stubFetch({ kb: "sess", kbs: [kbRow({ code_url: "https://code.example" })] });
    const { result } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reason).toBe(REASON_NO_CODE_REPOS));
    expect(result.current.reader).toBeUndefined();
  });

  it("a card with no corpus (capture pending): no reader and says so", async () => {
    stubFetch({ kb: "", kbs: [kbRow({ code_url: "https://code.example", code_repos: { "/work/example": "example" } })] });
    const { result } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reason).toBe(REASON_NO_CORPUS));
    expect(result.current.reader).toBeUndefined();
  });

  it("the kbs query failing: no reader, and the reason says the settings did not load", async () => {
    stubFetch({ kb: "sess", kbs: "error" });
    const { result } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reason).toBe(REASON_KBS_ERROR));
    expect(result.current.reader).toBeUndefined();
  });

  it("enabled=false issues no card and no kbs request; flipping it on issues exactly one each", async () => {
    const fetchFn = stubFetch({ kb: "sess", kbs: [kbRow({ code_url: "https://code.example", code_repos: { "/work/example": "example" } })] });
    const count = (needle: string) => fetchFn.mock.calls.filter((c) => String(c[0]).includes(needle)).length;
    const { result, rerender } = renderHook(({ on }: { on: boolean }) => useConvCodeReader(SID, COMMITS, on), {
      wrapper: wrapper(),
      initialProps: { on: false },
    });
    await new Promise((r) => setTimeout(r, 30));
    expect(count("/card")).toBe(0);
    expect(count("/api/kbs")).toBe(0);
    expect(result.current).toEqual({ reader: undefined, reason: undefined });
    rerender({ on: true });
    await waitFor(() => expect(result.current.reader).toBeDefined());
    expect(count("/card")).toBe(1);
    expect(count("/api/kbs")).toBe(1);
  });

  describe("in a terminal", () => {
    const copy = (n: number, over: object = {}) => ({ id: String(n).padStart(16, "0"), name: `c${n}`, folder: `/work/c${n}`, main: false, own: false, branch: `b${n}`, committed_at: null, ...over });
    const copies = { state: "listed", copies: [copy(0, { folder: "/work/example", main: true, own: true, branch: "main" }), copy(1), copy(2), copy(3)], more: 0 };
    const listed = (n: number, ...paths: string[]) => ({
      state: "listed",
      base_label: null,
      files: paths.map((path) => ({ path, status: "modified", added: 1, removed: 1, binary: false, stamp: "1" })),
      more: 0,
      unnamed: 0,
      truncated: false,
      place: { folder: `/work/c${n}`, name: `c${n}`, main: false, branch: `b${n}`, commits: 1, default_branch: false },
    });
    const files = ["/work/c1/done.rs", "/work/c1/open.rs", "/work/c2/a.rs", "/work/example/a.rs"].map((path) => ({ path, action: "edit", in_corpus: false, via_subagent: false }) as SessionFileOut);
    const place = { termId: "t1", files, filesAt: 1 };
    const kbs = [kbRow({ code_url: "https://code.example", code_repos: { "/work/example": "example" } })];

    it("the files of a copy that git has committed resolve, and only copies the session touched are read", async () => {
      const fetchFn = stubFetch({ kb: "sess", kbs, copies, changes: (id) => (id === copy(1).id ? listed(1, "open.rs") : null) });
      const { result } = renderHook(() => useConvCodeReader(SID, COMMITS, true, place), { wrapper: wrapper() });
      await waitFor(() => expect(result.current.reader?.repoFor("/work/c1/done.rs")).toEqual({ repo: "example", rel: "done.rs", ref: "b1" }));
      const r = result.current.reader!;
      expect(r.repoFor("/work/c1/open.rs")).toBeNull();
      expect(r.missReason!("/work/c1/open.rs")).toBe(MISS_NOT_COMMITTED);
      // The list of the second one failed.
      expect(r.missReason!("/work/c2/a.rs")).toBe(MISS_COMMITTED_UNKNOWN);
      expect(r.repoFor("/work/example/a.rs")).toEqual({ repo: "example", rel: "a.rs" });
      const asked = fetchFn.mock.calls.map((c) => String(c[0])).filter((u) => u.includes("/changes?"));
      expect(asked.map((u) => new URL(u, "http://kb.test").search)).toEqual([`?base=head&copy=${copy(1).id}`, `?base=head&copy=${copy(2).id}`]);
    });

    it("a list that leaves files out proves nothing", async () => {
      stubFetch({ kb: "sess", kbs, copies, changes: () => ({ ...listed(1), more: 3 }) });
      const { result } = renderHook(() => useConvCodeReader(SID, COMMITS, true, place), { wrapper: wrapper() });
      await waitFor(() => expect(result.current.reader?.missReason!("/work/c1/done.rs")).toBe(MISS_COMMITTED_UNKNOWN));
    });

    it("a project kb-code does not have is not asked for its copies", async () => {
      const fetchFn = stubFetch({ kb: "sess", kbs: [kbRow({ code_url: "https://code.example" })], copies });
      const { result } = renderHook(() => useConvCodeReader(SID, COMMITS, true, place), { wrapper: wrapper() });
      await waitFor(() => expect(result.current.reason).toBe(REASON_NO_CODE_REPOS));
      expect(fetchFn.mock.calls.some((c) => String(c[0]).includes("/api/terms/"))).toBe(false);
    });
  });

  it("the result keeps its identity across rerenders with the same inputs", async () => {
    stubFetch({ kb: "sess", kbs: [kbRow({ code_url: "https://code.example", code_repos: { "/work/example": "example" } })] });
    const { result, rerender } = renderHook(() => useConvCodeReader(SID, COMMITS), { wrapper: wrapper() });
    await waitFor(() => expect(result.current.reader).toBeDefined());
    const first = result.current;
    rerender();
    rerender();
    expect(result.current).toBe(first);
  });
});
