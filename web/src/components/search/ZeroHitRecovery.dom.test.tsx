// @vitest-environment jsdom
// Without an embedding model the daemon refuses hybrid and semantic: the way out of an empty search must not try them.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import ZeroHitRecovery from "./ZeroHitRecovery";

const asked = vi.hoisted(() => [] as { mode?: string; scope?: string }[]);
vi.mock("../../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/client")>()),
  search: async (_q: string, o: { mode?: string; scope?: string }) => {
    asked.push(o);
    return { hits: [], ms: 1, embed_ms: 0, cache_hit: false };
  },
}));

function mount(noModel: boolean) {
  asked.length = 0;
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 404 })));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <ZeroHitRecovery q="pears" mode="keyword" scope="one" kb="docs" activeKb="docs" filters={{}} hasFilters={false} noModel={noModel} set={vi.fn()} setMany={vi.fn()} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("ZeroHitRecovery", () => {
  it("neither tries nor offers the modes a kb without a model refuses", async () => {
    mount(true);
    await waitFor(() => expect(asked).toHaveLength(1));
    expect(asked[0]).toMatchObject({ mode: "keyword", scope: "all" });
    expect(screen.queryByText(/hybrid|semantic/)).toBeNull();
  });

  it("tries both where there is a model", async () => {
    mount(false);
    await waitFor(() => expect(asked).toHaveLength(3));
    expect(asked.map((o) => o.mode).sort()).toEqual(["hybrid", "keyword", "semantic"]);
  });
});
