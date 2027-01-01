// @vitest-environment jsdom
//
// "Before you switch off": rows stay where they were first seen, a filter keeps what it showed, the arrow keys go
// from row to row, and Back from a terminal finds the same row.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Link, MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { mkLive, mkTerm, ordered } from "../hub/switchTestKit";

const m = vi.hoisted(() => ({ terms: [] as unknown[], live: [] as unknown[], loading: false, error: false }));
vi.mock("../../hooks/useLiveSessions", async (load) => ({ ...(await load<typeof import("../../hooks/useLiveSessions")>()), useLiveSessions: () => ({ rows: m.live, loading: m.loading, error: m.error }) }));
vi.mock("../hub/useSwitchRows", () => ({ useSwitchRows: () => ordered(m.terms as TermRow[], m.live as LiveStatusRow[]) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: false, isError: false }) }));
vi.mock("../groups/useGroups", () => ({ useGroups: () => ({}) }));
vi.mock("../groups/heldPlaces", async (load) => ({ ...(await load<typeof import("../groups/heldPlaces")>()), useFreshPlaces: () => undefined }));
vi.mock("../pause/usePause", () => ({ useTermMemory: () => ({ mem: null }) }));

import { saveDraft } from "../phone/composerDraft";
import { BeforeOff, resetBeforeOff, TYPED_AGAIN_MS } from "./BeforeOff";

const Where = () => <output data-testid="where">{useLocation().pathname}</output>;
const mount = () => {
  const client = new QueryClient();
  const tree = () => (
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={["/terminals/_before-off"]}>
        <BeforeOff />
        <Where />
      </MemoryRouter>
    </QueryClientProvider>
  );
  const page = render(tree());
  return { ...page, again: () => page.rerender(tree()) };
};
const order = (): (string | null)[] => screen.getAllByTestId("rrow").map((r) => r.getAttribute("data-term"));
const part = (id: string, kind: "main" | "act"): HTMLElement =>
  document.querySelector<HTMLElement>(`[data-term="${id}"] [data-rrow="${kind}"]`)!;

beforeEach(() => {
  resetBeforeOff();
  localStorage.clear();
  m.loading = false;
  m.error = false;
  m.terms = [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p2" })];
  m.live = [mkLive("s-a", { state: "working" }), mkLive("s-b")];
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string) =>
      Promise.resolve(
        String(url).includes("/api/terms/typed")
          ? new Response(JSON.stringify({ available: true, terms: [{ id: "a", typed: false }, { id: "b", typed: true }] }))
          : new Response("", { status: 404 }),
      ),
    ),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("BeforeOff", () => {
  it("moves no row when the states change, and a filter keeps what it showed", async () => {
    const page = mount();
    await waitFor(() => expect(screen.getByTestId("before-off-head").textContent).toContain("1 has text that was not sent"));
    expect(order()).toEqual(["a", "b"]);
    fireEvent.click(screen.getByRole("button", { name: "At work 1" }));
    expect(order()).toEqual(["a"]);
    m.live = [mkLive("s-a"), mkLive("s-b", { state: "working" })];
    page.again();
    // The one that stopped stays, the one that started joins it, each in its own place.
    expect(order()).toEqual(["a", "b"]);
    expect(within(screen.getAllByTestId("rrow")[0]).getByTestId("rrow-line").textContent).toContain("Has finished");
  });

  it("goes from row to row with the arrows, to the row's button and back", () => {
    mount();
    part("a", "main").focus();
    fireEvent.keyDown(part("a", "main"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(part("b", "main"));
    fireEvent.keyDown(part("b", "main"), { key: "ArrowRight" });
    expect(document.activeElement).toBe(part("b", "act"));
    fireEvent.keyDown(part("b", "act"), { key: "ArrowLeft" });
    expect(document.activeElement).toBe(part("b", "main"));
  });

  it("opens the details under the row, with what switching off means first", async () => {
    mount();
    fireEvent.click(part("b", "main"));
    expect(part("b", "main").getAttribute("aria-expanded")).toBe("true");
    const details = screen.getByTestId("rrow-details");
    await waitFor(() => expect(details.textContent).toContain("The text in its input box is lost."));
    expect(details.firstElementChild?.getAttribute("data-testid")).toBe("rrow-lead");
  });

  it("opens a terminal by the row's button, and coming back finds that row", () => {
    const page = mount();
    fireEvent.click(part("b", "act"));
    expect(screen.getByTestId("where").textContent).toBe("/terminals/b");
    page.unmount();
    mount();
    expect(document.activeElement).toBe(part("b", "act"));
  });

  it("comes back to the filter that was chosen, with the rows it showed", () => {
    const page = mount();
    fireEvent.click(screen.getByRole("button", { name: "At work 1" }));
    fireEvent.click(part("a", "act"));
    page.unmount();
    m.live = [mkLive("s-a"), mkLive("s-b")];
    mount();
    expect(screen.getByRole("button", { name: "At work 0" }).getAttribute("aria-pressed")).toBe("true");
    expect(document.activeElement).toBe(part("a", "act"));
  });

  it("starts anew when it is opened by a link", () => {
    const page = mount();
    fireEvent.click(part("b", "main"));
    fireEvent.click(screen.getByRole("button", { name: "At work 1" }));
    page.unmount();
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/"]}>
          <Routes>
            <Route path="/" element={<Link to="/off">go</Link>} />
            <Route path="/off" element={<BeforeOff />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByText("go"));
    expect(order()).toEqual(["a", "b"]);
    expect(screen.queryByTestId("rrow-details")).toBeNull();
  });

  it("says nothing of the cost before the agents have answered, and does not say yes when they cannot be read", () => {
    m.loading = true;
    const page = mount();
    expect(screen.queryByTestId("before-off-head")).toBeNull();
    m.loading = false;
    m.error = true;
    page.again();
    const head = screen.getByTestId("before-off-head").textContent;
    expect(head).toContain("kb cannot look now.");
    expect(head).not.toContain("You can switch off.");
  });

  it("does not go on saying that a box is empty when the reads fail", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      mount();
      await waitFor(() => expect(screen.getByTestId("before-off-head").textContent).toContain("1 has text that was not sent"));
      vi.stubGlobal("fetch", vi.fn(() => Promise.reject(new TypeError("down"))));
      await vi.advanceTimersByTimeAsync(TYPED_AGAIN_MS + 100);
      await waitFor(() => expect(screen.getByTestId("before-off-head").textContent).toContain("2 cannot be read"));
    } finally {
      vi.useRealTimers();
    }
  });

  it("counts a message written in kb and not sent", () => {
    saveDraft("a", "half a sentence");
    mount();
    expect(screen.getByRole("button", { name: /^Typed, not sent/ })).toBeTruthy();
    fireEvent.click(part("a", "main"));
    expect(screen.getByTestId("rrow-lead").textContent).toContain("stays in this browser for one day");
  });
});
