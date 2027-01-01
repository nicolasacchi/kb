// @vitest-environment jsdom
//
// How often the left column draws its rows. Every drawing of a row asks for its hover preview once, so the stand-in for
// that is the counter; the list, its rows, their links and the clock are the real ones.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useParams } from "react-router-dom";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false },
  drawn: [] as string[],
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));
vi.mock("../enginePool", async () => ({ ...(await import("./openTestKit")), prepareTerminal: () => undefined }));
vi.mock("../useOpenTerminals", () => import("./openTestKit"));
vi.mock("../starts/useTermStarts", () => ({ useTermStarts: () => undefined }));
vi.mock("../peek", () => ({
  usePeekTrigger: (id: string) => {
    m.drawn.push(id);
    return { onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} };
  },
}));

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { resetPlacesForTest } from "../groups/heldPlaces";
import { HubSwitcher } from "./HubSwitcher";
import { resetOpen } from "./openTestKit";
import { resetScopeForTest } from "./scopeHere";
import { mkLive, mkTerm } from "./switchTestKit";
import { fromHubState } from "./termHub";
import { LABELS_KEY } from "./termPrefs";

const NOW_S = 1_000_000_000;
const IDS = ["a", "b", "c", "d", "e"];

const live = (id: string, over: Partial<LiveStatusRow> = {}): LiveStatusRow => mkLive(`s-${id}`, { state: "working", since_unix: NOW_S - 300, ...over });
// The same objects from one answer to the next while nothing changed, as the shared caches hand them out.
const TERMS: TermRow[] = IDS.map((id, i) => mkTerm(id, { cwd: "/w/p1", state: "working", started_unix: 100 + i }));
const LIVE = IDS.map((id) => live(id));

function Page() {
  const { id } = useParams();
  const { pathname, search, state } = useLocation();
  return (
    <>
      <HubSwitcher currentId={id ?? null} />
      <i data-testid="where" data-state={JSON.stringify(state)}>
        {pathname + search}
      </i>
    </>
  );
}

const qc = new QueryClient();
const tree = () => (
  <QueryClientProvider client={qc}>
    <MemoryRouter initialEntries={[{ pathname: "/terminals/a", state: fromHubState(1) }]}>
      <Routes>
        <Route path="/terminals/:id" element={<Page />} />
      </Routes>
    </MemoryRouter>
  </QueryClientProvider>
);

const row = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-switch-row][data-term="${id}"]`)!;
const age = (id: string): string | null | undefined => row(id).querySelector(".kb-runbadge__age")?.textContent;
const where = (): HTMLElement => screen.getByTestId("where");
/** The rows drawn since the last look, each once. */
const drawn = (): string[] => [...new Set(m.drawn.splice(0))].sort();

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_S * 1000 });
  vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
  window.localStorage.clear();
  resetPlacesForTest();
  resetScopeForTest();
  m.terms = { terms: TERMS, isLoading: false, isError: false };
  m.live = { rows: LIVE, loading: false };
  m.drawn.length = 0;
});
afterEach(() => {
  cleanup();
  resetOpen();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("what the left column draws", () => {
  it("one terminal that changed: its row, and no other", () => {
    const { rerender } = render(tree());
    expect(drawn()).toEqual(IDS);

    m.live = { rows: LIVE.map((r) => (r.session_id === "s-c" ? live("c", { last_tool: "Bash" }) : r)), loading: false };
    rerender(tree());
    expect(within(row("c")).getByTestId("switch-headline").textContent).toBe("Last tool started: Bash");
    expect(m.drawn).toEqual(["c"]);
  });

  it("whatever a row says follows its terminal: state, time, question, pin and name", () => {
    const { rerender } = render(tree());
    const give = (term: Partial<TermRow>, over: Partial<LiveStatusRow> = {}): HTMLElement => {
      m.terms = { ...m.terms, terms: TERMS.map((t) => (t.id === "c" ? { ...t, ...term } : t)) };
      m.live = { rows: LIVE.map((r) => (r.session_id === "s-c" ? live("c", over) : r)), loading: false };
      m.drawn.length = 0;
      rerender(tree());
      return row("c");
    };
    expect(give({ state: "waiting" }, { state: "waiting", since_unix: NOW_S - 120 }).dataset.run).toBe("idle");
    expect(drawn()).toEqual(["c"]);
    expect([age("c"), age("b")]).toEqual(["2m", "5m"]);
    expect(give({ blocked: true }, { blocked: true, blocked_since_unix: NOW_S - 60 }).dataset.run).toBe("needs");
    expect(drawn()).toEqual(["c"]);
    expect(within(give({ pinned: true })).getByTestId("switch-pin")).toBeTruthy();
    expect(give({ label: "build box" }).querySelector(".kb-hubsw__name")?.textContent).toBe("build box");
  });

  it("a name given in another tab shows here", () => {
    render(tree());
    window.localStorage.setItem(LABELS_KEY, JSON.stringify([["c", "release box"]]));
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: LABELS_KEY })));
    expect(row("c").querySelector(".kb-hubsw__name")?.textContent).toBe("release box");
  });

  it("a tick of the clock: the elapsed times, and no row", () => {
    render(tree());
    expect(IDS.map(age)).toEqual(["5m", "5m", "5m", "5m", "5m"]);
    m.drawn.length = 0;

    act(() => void vi.advanceTimersByTime(60_000));
    expect(IDS.map(age)).toEqual(["6m", "6m", "6m", "6m", "6m"]);
    expect(m.drawn).toEqual([]);
  });

  it("a switch: the row that was open and the one that is, and every link still counts the way back", () => {
    render(tree());
    drawn();
    fireEvent.click(row("b"));
    expect([where().textContent, where().dataset.state]).toEqual(["/terminals/b", JSON.stringify(fromHubState(2))]);
    expect(drawn()).toEqual(["a", "b"]);

    // The row of `d` was not drawn again, and its link is one further all the same.
    fireEvent.click(row("d"));
    expect([where().textContent, where().dataset.state]).toEqual(["/terminals/d", JSON.stringify(fromHubState(3))]);
    expect(drawn()).toEqual(["b", "d"]);

    // The open one is a link to where the page is: nothing is counted for it.
    fireEvent.click(row("d"));
    expect(where().dataset.state).toBe(JSON.stringify(fromHubState(3)));
  });

  it("after a switch, Open beside on a row that was not drawn again is beside the terminal that is open now", () => {
    render(tree());
    fireEvent.click(row("b"));
    drawn();
    fireEvent.click(within(row("e").closest("li")!).getByTestId("switch-beside"));
    expect(where().textContent).toBe("/terminals/b?beside=e");
  });
});
