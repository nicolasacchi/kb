// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

const m = vi.hoisted(() => ({ history: [] as { query: string | null }[], saved: [] as object[], fetchHistory: vi.fn() }));
vi.mock("../../api/history", () => ({ fetchHistory: m.fetchHistory }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ user: "ann" }) }));
vi.mock("../../hooks/useSavedQueries", () => ({ useSavedQueries: () => ({ queries: m.saved }) }));

import SearchStart, { lastSearches } from "./SearchStart";

function show(history: string[], saved: object[] = []) {
  m.fetchHistory.mockReset().mockResolvedValue(history.map((query) => ({ query })));
  m.saved = saved;
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <SearchStart kb="notes" />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
afterEach(cleanup);

describe("Search before anything is asked", () => {
  it("offers the last five different searches, each as a link with its corpus", async () => {
    show(["tabs", "Tabs", " disk space ", "", "a", "b", "c", "d"]);
    const list = await screen.findByRole("navigation", { name: "Your last searches" });
    expect(within(list).getAllByRole("link").map((a) => a.textContent)).toEqual(["tabs", "disk space", "a", "b", "c"]);
    expect(within(list).getByRole("link", { name: "disk space" }).getAttribute("href")).toBe("/search?kb=notes&q=disk+space");
    expect(m.fetchHistory).toHaveBeenCalledWith("notes", expect.objectContaining({ kind: "search", user: "ann" }));
  });

  it("then the saved ones of this page, and no other", async () => {
    show([], [
      { name: "Mine", path: "/search", search: "?q=x&tags=pm", saved_at: 1 },
      { name: "A list", path: "/", search: "?tags=pm", saved_at: 1 },
    ]);
    const list = await screen.findByRole("navigation", { name: "Saved searches" });
    expect(within(list).getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual(["/search?q=x&tags=pm"]);
  });

  it("with neither it says what to do", async () => {
    show([]);
    await waitFor(() => expect(screen.getByText("What are you looking for?")).toBeTruthy());
  });
});

describe("lastSearches", () => {
  it("keeps the newest of the same words", () => {
    expect(lastSearches(["B", null, "b", "a"], 5)).toEqual(["B", "a"]);
  });
});
