// @vitest-environment jsdom
// What is asked about the words of a search is pinned with `kb search` (`tests/fixtures/search-asks.json`), it is asked
// once, and a page without an answer goes on.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { SearchedKind } from "../api/generated/SearchedKind";
import { searchAsks } from "../test/searchAsks";
import { useSearchWords } from "./useSearchWords";

const sent: { path: string; body: unknown }[] = [];
let answer: () => Promise<Response>;

beforeEach(() => {
  sent.length = 0;
  answer = async () => new Response(JSON.stringify({ missing: ["shde"], near: null, each_found: false }));
  vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
    sent.push({ path: new URL(url, "http://kb.test").pathname, body: JSON.parse(String(init?.body)) });
    return answer();
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function about(text: string, kinds: string[], on = true, kb?: string) {
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return renderHook(() => useSearchWords({ q: text, entered: text, on, kinds: kinds as SearchedKind[], kb }), { wrapper });
}

describe("useSearchWords", () => {
  it("asks what the shared file says", async () => {
    expect(searchAsks.words.length).toBeGreaterThan(0);
    for (const { searched, body } of searchAsks.words) {
      sent.length = 0;
      const { result, unmount } = about(searched.text, searched.kinds);
      expect(result.current.waiting).toBe(true);
      await waitFor(() => expect(result.current.answer?.missing).toEqual(["shde"]));
      expect(sent).toEqual([{ path: "/api/search/words", body }]);
      unmount();
    }
  });

  it("a search in one corpus asks about that corpus", async () => {
    about("paint", ["documents"], true, "notes");
    await waitFor(() => expect(sent).toEqual([{ path: "/api/search/words", body: { text: "paint", kb: "notes" } }]));
  });

  it("is quiet when it is not wanted", () => {
    const { result } = about("paint", ["boards"], false);
    expect(result.current).toEqual({ waiting: false });
    expect(sent).toEqual([]);
  });

  it("a daemon that does not know the question is asked once, and nothing is waited for", async () => {
    answer = async () => new Response("", { status: 404 });
    const { result } = about("paint", ["boards"]);
    await waitFor(() => expect(result.current.waiting).toBe(false));
    expect(result.current.answer).toBeUndefined();
    expect(sent).toHaveLength(1);
  });
});
