// @vitest-environment jsdom
// CONVREADER - the Conversation view's code reader comes from data kb already serves: the session
// card's corpus, that corpus's code_url and declared code_repos off the shared kbs query, and the
// commit list. No request goes anywhere else, kb-code included.

import type { ReactNode } from "react";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CommitOut } from "../../api/generated/CommitOut";
import { REASON_KBS_ERROR, REASON_NO_CODE_REPOS, REASON_NO_CODE_URL, REASON_NO_CORPUS, useConvCodeReader } from "./useConvCodeReader";

const SID = "abcdef01-2345-6789-abcd-ef0123456789";
const FULL = "abcdef1234567890abcdef1234567890abcdef12";
const COMMITS: CommitOut[] = [{ kind: "commit", sha: FULL.slice(0, 7), sha_full: FULL, repo_root: "/work/example", resolved: true, trailers: [] }];

interface Net {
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
