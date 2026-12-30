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

function mount(noModel: boolean, kb: string | null = "docs", filtered = false) {
  asked.length = 0;
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 404 })));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <ZeroHitRecovery q="pears" mode="keyword" kb={kb ?? undefined} filters={{ tags: ["pm"] }} hasFilters={filtered} noModel={noModel} set={vi.fn()} setMany={vi.fn()} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const settle = () => new Promise((r) => setTimeout(r, 20));

describe("ZeroHitRecovery", () => {
  it("neither tries nor offers the ways a corpus without a model refuses", async () => {
    mount(true);
    await settle();
    expect(asked).toEqual([]);
    expect(screen.queryByText(/meaning/i)).toBeNull();
  });

  it("tries the other two ways where there is a model, in that corpus, and names them plainly", async () => {
    mount(false);
    await waitFor(() => expect(asked).toHaveLength(2));
    expect(asked.map((o) => o.mode).sort()).toEqual(["hybrid", "semantic"]);
    expect(asked.every((o) => o.scope === "one")).toBe(true);
    expect(screen.getByText("Words and meaning")).toBeTruthy();
    expect(screen.getByText("Meaning only")).toBeTruthy();
  });

  it("with filters in force it also tries without them", async () => {
    mount(true, "docs", true);
    await waitFor(() => expect(asked).toHaveLength(1));
    expect(asked[0]).toMatchObject({ mode: "keyword", scope: "one" });
    expect(asked[0]).not.toHaveProperty("tags");
    expect(screen.getByText("Without the filters")).toBeTruthy();
  });

  it("a search in every corpus is not tried again: it is the slow one", async () => {
    mount(false, null, true);
    await settle();
    expect(asked).toEqual([]);
  });
});
