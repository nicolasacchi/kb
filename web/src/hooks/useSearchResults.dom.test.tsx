// @vitest-environment jsdom
// "No matches" may only be said about the question on screen: until its own answer is here the state is `pending`.
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useSearchResults, type UseSearchArgs } from "./useSearchResults";

const api = vi.hoisted(() => ({ search: vi.fn() }));
vi.mock("../api/client", () => ({ search: api.search }));

const answer = (...ids: string[]) => ({ hits: ids.map((id) => ({ id })), ms: 1, embed_ms: 0, cache_hit: false });
const ask = (over: Partial<UseSearchArgs>): UseSearchArgs => ({ q: "pears", mode: "keyword", scope: "one", kb: "docs", limit: 50, ...over });

function mount(first: UseSearchArgs) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  return renderHook((a: UseSearchArgs) => useSearchResults(a), { wrapper, initialProps: first });
}

afterEach(() => {
  cleanup();
  api.search.mockReset();
});

describe("useSearchResults", () => {
  it("is pending while the kb is not known yet, and asks nothing", () => {
    const h = mount(ask({ kb: undefined }));
    expect(h.result.current.pending).toBe(true);
    expect(api.search).not.toHaveBeenCalled();
  });

  it("is pending from the very render the question changes, with the old hits still there", async () => {
    api.search.mockResolvedValueOnce(answer("a", "b"));
    const h = mount(ask({}));
    await waitFor(() => expect(h.result.current.pending).toBe(false));
    expect(h.result.current.hits).toHaveLength(2);

    let land: (v: unknown) => void = () => {};
    api.search.mockReturnValueOnce(new Promise((res) => (land = res)));
    h.rerender(ask({ q: "plums" }));
    expect(h.result.current.pending).toBe(true);
    expect(h.result.current.hits).toHaveLength(2);
    await waitFor(() => expect(api.search).toHaveBeenCalledTimes(2));
    expect(h.result.current.pending).toBe(true);
    await act(async () => land(answer()));
    await waitFor(() => expect(h.result.current.pending).toBe(false));
    expect(h.result.current.hits).toHaveLength(0);
  });

  it("a failure is not pending, and retry asks again", async () => {
    api.search.mockRejectedValueOnce(new Error("no route to host"));
    const h = mount(ask({}));
    await waitFor(() => expect(h.result.current.error).toBe("no route to host"));
    expect(h.result.current.pending).toBe(false);
    api.search.mockResolvedValueOnce(answer("a"));
    act(() => h.result.current.retry());
    await waitFor(() => expect(h.result.current.hits).toHaveLength(1));
    expect(h.result.current.error).toBeNull();
  });
});
