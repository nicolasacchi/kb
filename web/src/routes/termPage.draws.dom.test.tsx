// @vitest-environment jsdom
//
// How often the terminal page draws what stands in it when another terminal is opened. The pane is a stand-in that
// counts; the page, the column of terminals and the shell are the real ones.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useNavigate, type NavigateFunction } from "react-router-dom";

const seen = vi.hoisted(() => ({ panes: [] as string[] }));
vi.mock("../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
vi.mock("../terminal/rail/registerTabs", () => ({}));
vi.mock("../terminal/split/TermPane", () => ({
  TermPane: ({ termId }: { termId: string }) => {
    seen.panes.push(termId);
    return <i data-testid="pane">{termId}</i>;
  },
}));

import TermPageRoute from "./termPage";
import { clearPool } from "../terminal/enginePool";
import { resetPlacesForTest } from "../terminal/groups/heldPlaces";
import { mkTerm } from "../terminal/hub/switchTestKit";

let go: NavigateFunction;
function Nav() {
  go = useNavigate();
  return null;
}

beforeEach(() => {
  localStorage.clear();
  resetPlacesForTest();
  seen.panes = [];
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList);
  const terms = ["a", "b", "c"].map((id, i) => mkTerm(id, { cwd: "/w/p1", started_unix: 100 + i }));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown) => {
      const list = /\/api\/terms(\?|$)/.test(String(url));
      return new Response(JSON.stringify(list ? { terms } : {}), { status: list ? 200 : 404, headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  cleanup();
  clearPool();
  vi.unstubAllGlobals();
});

it("opening another terminal draws its pane once", async () => {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={["/terminals/a"]}>
        <Nav />
        <Routes>
          <Route path="/terminals/:id" element={<TermPageRoute />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  expect((await screen.findByTestId("pane")).textContent).toBe("a");
  for (const id of ["b", "c", "a"]) {
    seen.panes = [];
    act(() => void go(`/terminals/${id}`));
    expect(screen.getByTestId("pane").textContent).toBe(id);
    expect(seen.panes).toEqual([id]);
  }
});
