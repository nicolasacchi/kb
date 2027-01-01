// @vitest-environment jsdom
//
// HUBSWITCH — the switcher column through the real component with mocked data hooks.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigationType } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false },
  prepare: vi.fn(),
  peek: vi.fn(),
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../enginePool", async () => ({ ...(await import("./openTestKit")), prepareTerminal: m.prepare }));
vi.mock("../useOpenTerminals", () => import("./openTestKit"));
vi.mock("../starts/useTermStarts", () => ({ useTermStarts: () => undefined }));
vi.mock("../peek", () => ({
  usePeekTrigger: (...args: unknown[]) => {
    m.peek(...args);
    return { onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} };
  },
}));

import { HubSwitcher } from "./HubSwitcher";
import { closedIds, hold, resetOpen, setLastShown } from "./openTestKit";
import { resetPlacesForTest } from "../groups/heldPlaces";
import { __resetMarks, setMarks } from "../notify/attention";
import { fixtureTerms, mkLive, mkTerm } from "./switchTestKit";
import { keepScope, resetScopeForTest } from "./scopeHere";
import { fromHubState } from "./termHub";
import { togglePin } from "./termPrefs";

/** The mocked clock, in unix seconds. */
const NOW_S = 1_000_000_000;

function Where() {
  const l = useLocation();
  const type = useNavigationType();
  return (
    <div data-testid="where" data-nav={type} data-state={JSON.stringify(l.state ?? null)}>
      {l.pathname + l.search}
    </div>
  );
}

let qc: QueryClient;
const tree = (currentId: string | null, state?: unknown, search = "") => (
  <QueryClientProvider client={qc}>
    <MemoryRouter initialEntries={[{ pathname: currentId ? `/terminals/${currentId}` : "/terminals", search, state }]}>
      <Routes>
        <Route
          path="*"
          element={
            <>
              <HubSwitcher currentId={currentId} />
              <Where />
            </>
          }
        />
      </Routes>
    </MemoryRouter>
  </QueryClientProvider>
);

const mount = (currentId: string | null, state?: unknown) => render(tree(currentId, state));

const rowIds = (root: HTMLElement): string[] =>
  [...root.querySelectorAll("[data-switch-row]")].map((e) => e.getAttribute("data-term") ?? "");

/** The blocks of the list, each with its heading and its rows. */
const blocks = (): [string, string[]][] =>
  screen.queryAllByTestId("switch-block").map((b) => [within(b).getByRole("heading").textContent ?? "", rowIds(b)]);
const block = (project: string): HTMLElement => {
  const el = screen.getAllByTestId("switch-block").find((b) => b.dataset.block === `project:${project}`);
  if (!el) throw new Error(`no block for ${project}`);
  return el;
};

const get = (id: string): HTMLElement => {
  const el = document.querySelector<HTMLElement>(`[data-switch-row][data-term="${id}"]`);
  if (!el) throw new Error(`no switcher row for ${id}`);
  return el;
};

const endedButton = (): HTMLElement => screen.getByTestId("switch-ended-toggle");
/** Not on show: the style sheet hides it. */
const folded = (id: string): boolean => get(id).closest("[data-folded]") !== null;

const setData = (terms: TermRow[], live: LiveStatusRow[] = []): void => {
  m.terms = { terms, isLoading: false, isError: false };
  m.live = { rows: live, loading: false };
};

beforeEach(() => {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
  resetPlacesForTest();
  setData(fixtureTerms());
  m.prepare.mockClear();
  m.peek.mockClear();
  window.localStorage.clear();
  resetScopeForTest();
});
afterEach(() => {
  cleanup();
  resetOpen();
  act(() => __resetMarks());
  vi.unstubAllGlobals();
});

describe("HubSwitcher", () => {
  it("lists the projects by name and in each the oldest first; completed collapsed", () => {
    mount("b");
    expect(blocks()).toEqual([
      ["p1", ["a", "b"]],
      ["p2", ["e", "c"]],
    ]);
    expect(screen.getByRole("region", { name: "p1" })).toBe(block("p1"));
    expect(endedButton().textContent).toBe("Ended (1)");
    expect(endedButton().getAttribute("aria-expanded")).toBe("false");
    expect(rowIds(screen.getByTestId("switch-ended"))).toEqual(["d"]);
    expect(folded("d")).toBe(true);
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("2 need you");
  });

  it("every row stands where it stood whichever terminal is open, held or in need, and on the hub page", () => {
    const list = (): string[] => rowIds(screen.getByTestId("hub-switcher"));
    const { rerender } = mount("b");
    const before = list();
    expect(before).toEqual(["a", "b", "e", "c", "d"]);
    for (const id of ["a", "e", "c", null]) {
      if (id !== null) act(() => hold([id, "b", "c"]));
      rerender(tree(id));
      expect(list(), `${id}`).toEqual(before);
    }
    setData(fixtureTerms().map((t) => ({ ...t, blocked: t.id === "c", state: "working" as const })));
    rerender(tree("b"));
    expect(list()).toEqual(before);
  });

  it("a named group leads, under its own name, and is no project", () => {
    setData(fixtureTerms().map((t) => (t.id === "c" ? { ...t, group: "g1", group_name: "Zebra work" } : t)));
    mount("b");
    expect(blocks()).toEqual([
      ["Zebra work", ["c"]],
      ["p1", ["a", "b"]],
      ["p2", ["e"]],
    ]);
  });

  it("each group heading summarises its rows' run states, non-zero only, in attention order", () => {
    setData([
      ...fixtureTerms(),
      mkTerm("f", { cwd: "/w/p1", state: "working", started_unix: 250 }),
      mkTerm("g", { cwd: "/w/p1", started_unix: 150 }),
    ]);
    mount("b");
    expect(within(block("p1")).getByTestId("switch-group-summary").textContent).toBe(
      "1 needs you · 2 working · 1 idle",
    );
    expect(within(block("p2")).getByTestId("switch-group-summary").textContent).toBe(
      "1 needs you · 1 working",
    );
  });

  it("the header count says one terminal needs you, two need you", () => {
    setData([mkTerm("a", { blocked: true }), mkTerm("b")]);
    const { rerender } = mount("b");
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("1 needs you");
    setData([mkTerm("a", { blocked: true }), mkTerm("b", { blocked: true })]);
    rerender(tree("b"));
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("2 need you");
  });

  it("the header tallies the live terminals by run state (the completed ones are not counted)", () => {
    mount("b");
    const tally = screen.getByTestId("switch-tally");
    expect(within(tally).getByRole("img", { name: "Live terminals by state" })).toBeTruthy();
    const entries = [...tally.querySelectorAll("li")].map((li) => li.textContent?.replace(/\s+/g, " ").trim());
    expect(entries).toEqual(["needs you 2", "working 2"]);
  });

  it("marks the open row aria-current=page and no other", () => {
    mount("b");
    const rows = screen.getAllByTestId("switch-row");
    expect(rows.filter((r) => r.getAttribute("aria-current") === "page").map((r) => r.getAttribute("data-term"))).toEqual([
      "b",
    ]);
  });

  it("a row shows the name, the run state as a word with its elapsed time, project, harness and what it is doing", () => {
    setData(
      [mkTerm("x", { cwd: "/w/p9", harness: "omp", state: "working" })],
      [
        mkLive("s-x", {
          title: "Fix the thing",
          last_line: "an older line",
          last_tool: "Bash",
          state: "working",
          since_unix: NOW_S - 300,
        }),
      ],
    );
    mount("x");
    const row = screen.getByTestId("switch-row");
    expect(row.getAttribute("data-run")).toBe("working");
    expect(row.getAttribute("data-tier")).toBe("working");
    expect(row.querySelector(".kb-hubsw__name")?.textContent).toBe("Fix the thing");
    const badge = within(row).getByTestId("run-badge");
    expect(badge.getAttribute("data-run")).toBe("working");
    expect(badge.querySelector(".kb-runbadge__word")?.textContent).toBe("working");
    expect(badge.querySelector(".kb-runbadge__age")?.textContent).toBe("5m");
    expect(row.querySelector(".kb-hubsw__project")?.textContent).toBe("p9");
    expect(row.querySelector(".kb-hubsw__meta")?.textContent).toBe("omp");
    // A working terminal says the tool in flight, not the last line of an earlier turn.
    expect(within(row).getByTestId("switch-headline").textContent).toBe("Last tool started: Bash");
    // The link's name reads title, run word, project and harness, in that order.
    expect(screen.getByRole("link", { name: /Fix the thing.*working.*p9.*omp/ })).toBe(row);
  });

  it("a terminal with no known harness has no dangling separator in its meta", () => {
    // What the daemon lists for a holder that does not answer: every runner fact null.
    const nv1 = JSON.parse(
      '{"id":"nv1","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}',
    ) as TermRow;
    setData([mkTerm("x", { cwd: "/w/p9", harness: "omp" }), mkTerm("fs", { cwd: "/w/p9", renderer: "fullscreen" }), nv1]);
    mount("x");
    const meta = (id: string): string | null => get(id).querySelector(".kb-hubsw__meta")?.textContent ?? null;
    expect(meta("nv1")).toBeNull();
    expect(get("nv1").querySelector(".kb-hubsw__project")?.textContent).toBe("Not answering");
    expect(get("nv1").textContent).not.toMatch(/\u00b7\s*(Nothing|$)/);
    expect(within(get("nv1")).getByTestId("switch-headline").textContent).toBe("Nothing else is known about this terminal");
    // Rows whose facts are known read as before.
    expect(meta("x")).toBe("omp");
    expect(meta("fs")).toBe("claude \u00b7 own screen");
  });

  it("an idle row's headline is the last line of its turn", () => {
    setData([mkTerm("x", { cwd: "/w/p9" })], [mkLive("s-x", { last_line: "All 12 tests pass" })]);
    mount("x");
    const row = screen.getByTestId("switch-row");
    expect(within(row).getByTestId("run-badge").textContent).toContain("idle");
    expect(within(row).getByTestId("switch-headline").textContent).toBe("All 12 tests pass");
  });

  it("every run state is spelled out on its row", () => {
    setData([
      mkTerm("n", { blocked: true }),
      mkTerm("w", { state: "working" }),
      mkTerm("s", { state: "stalled" }),
      mkTerm("i"),
      mkTerm("u", { session_id: null }),
      mkTerm("e", { pane_dead: true }),
    ]);
    mount("n");
    const word = (id: string): string | null | undefined =>
      within(get(id)).getByTestId("run-badge").querySelector(".kb-runbadge__word")?.textContent;
    expect(word("n")).toBe("needs you");
    expect(word("w")).toBe("working");
    expect(word("s")).toBe("stalled");
    expect(word("i")).toBe("idle");
    expect(word("u")).toBe("starting");
    expect(word("e")).toBe("ended");
    for (const [id, run] of [
      ["n", "needs"],
      ["w", "working"],
      ["s", "stalled"],
      ["i", "idle"],
      ["u", "starting"],
      ["e", "ended"],
    ]) {
      expect(get(id).getAttribute("data-run"), id).toBe(run);
    }
  });

  it("the context meter shows only when the harness reported context use, toned by how full it is", () => {
    setData(
      [mkTerm("lo", { cwd: "/w/p1" }), mkTerm("hi", { cwd: "/w/p1" }), mkTerm("none", { cwd: "/w/p1" })],
      [
        mkLive("s-lo", { status: { context_pct: 41.6 } }),
        mkLive("s-hi", { status: { context_pct: 95 } }),
        mkLive("s-none"),
      ],
    );
    mount("lo");
    const lo = within(get("lo")).getByRole("img", { name: "Context 42%" });
    expect(lo.getAttribute("data-tone")).toBe("accent");
    expect(within(get("lo")).getByTestId("switch-context").textContent).toBe("Context 42%");
    expect(within(get("hi")).getByRole("img", { name: "Context 95%" }).getAttribute("data-tone")).toBe("err");
    expect(within(get("none")).queryByTestId("switch-context")).toBeNull();
    expect(within(get("none")).queryByRole("img", { name: /Context/ })).toBeNull();
  });

  it("a pinned row carries the pin icon, named; the others do not", () => {
    togglePin("b");
    mount("a");
    expect(within(within(get("b")).getByTestId("switch-pin")).getByRole("img", { name: "pinned" })).toBeTruthy();
    // A pin is not a run state: the row still says what the terminal is doing.
    expect(get("b").getAttribute("data-run")).toBe("working");
    expect(within(get("a")).queryByTestId("switch-pin")).toBeNull();
    expect(within(get("c")).queryByTestId("switch-pin")).toBeNull();
  });

  it("asks and finished marks carry different text and test ids", () => {
    act(() =>
      setMarks({
        c: { asks: true, finishedUnseen: false },
        b: { asks: false, finishedUnseen: true },
      }),
    );
    mount("a");
    const c = get("c");
    const b = get("b");
    expect(within(c).getByTestId("mark-asks").textContent).toContain("asks");
    expect(within(c).queryByTestId("mark-finished")).toBeNull();
    expect(within(b).getByTestId("mark-finished").textContent).toContain("finished");
    expect(within(b).queryByTestId("mark-asks")).toBeNull();
    expect(within(c).getByTestId("mark-asks").textContent).not.toBe(within(b).getByTestId("mark-finished").textContent);
  });

  it("a mark written after mount appears without a reload", () => {
    mount("a");
    expect(screen.queryByTestId("mark-asks")).toBeNull();
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    expect(screen.getByTestId("mark-asks")).toBeTruthy();
  });

  it("a row is a link to its terminal", () => {
    mount("a");
    const link = get("c");
    expect(link.getAttribute("href")).toBe("/terminals/c");
    fireEvent.click(link);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/c");
  });

  it("the open terminal's own row keeps the from-hub depth; another terminal's row raises it by one", () => {
    mount("a", fromHubState(1));
    const where = screen.getByTestId("where");
    const state = (): unknown => JSON.parse(where.getAttribute("data-state") ?? "null");
    fireEvent.click(get("a"));
    fireEvent.click(get("a"));
    expect(where.textContent).toBe("/terminals/a");
    expect(where.getAttribute("data-nav")).not.toBe("PUSH");
    expect(state()).toEqual(fromHubState(1));
    fireEvent.click(get("c"));
    expect(where.textContent).toBe("/terminals/c");
    expect(where.getAttribute("data-nav")).toBe("PUSH");
    expect(state()).toEqual(fromHubState(2));
  });

  it("pressing a row of another terminal prepares it; the open terminal's row never does", () => {
    mount("a");
    fireEvent.pointerDown(get("a"));
    fireEvent.keyDown(get("a"), { key: "Enter" });
    expect(m.prepare).not.toHaveBeenCalled();
    fireEvent.pointerDown(get("c"));
    expect(m.prepare.mock.calls).toEqual([["c"]]);
    fireEvent.keyDown(get("b"), { key: "Enter" });
    expect(m.prepare.mock.calls).toEqual([["c"], ["b"]]);
    // A press that opens a new tab leaves this page's connection alone.
    fireEvent.pointerDown(get("e"), { ctrlKey: true });
    fireEvent.pointerDown(get("e"), { button: 1 });
    expect(m.prepare).toHaveBeenCalledTimes(2);
  });

  it("every row is a peek trigger on the right, disabled for the open terminal", () => {
    mount("a");
    expect(m.peek).toHaveBeenCalledWith("c", { disabled: false, side: "right" });
    expect(m.peek).toHaveBeenCalledWith("a", { disabled: true, side: "right" });
    expect(m.peek).not.toHaveBeenCalledWith("a", { disabled: false, side: "right" });
  });

  it("a change to one terminal re-renders its row only", () => {
    const { rerender } = mount("b");
    // Every row render calls the (mocked) peek hook once.
    const renders = (id: string): number => m.peek.mock.calls.filter((c) => c[0] === id).length;
    const before = { a: renders("a"), c: renders("c"), e: renders("e") };
    setData(fixtureTerms().map((t) => (t.id === "c" ? { ...t, state: "stalled" as const } : t)));
    rerender(tree("b"));
    expect(within(get("c")).getByTestId("run-badge").textContent).toContain("stalled");
    expect(renders("c")).toBeGreaterThan(before.c);
    expect(renders("a")).toBe(before.a);
    expect(renders("e")).toBe(before.e);
  });

  it("a live poll that changes one of three terminals renders one row", () => {
    const terms = ["a", "b", "c"].map((id) => mkTerm(id, { cwd: "/w/p1", state: "working" }));
    // Every answer is new objects: a row must not depend on their identity.
    const answer = (toolOfC: string): LiveStatusRow[] =>
      ["a", "b", "c"].map((id) =>
        mkLive(`s-${id}`, { state: "working", last_tool: id === "c" ? toolOfC : "Bash", status: { context_pct: 40 } }),
      );
    setData(terms, answer("Bash"));
    const { rerender } = mount("b");
    m.peek.mockClear();
    setData(terms, answer("Read"));
    rerender(tree("b"));
    expect(m.peek.mock.calls.map((c) => c[0])).toEqual(["c"]);
    expect(within(get("c")).getByTestId("switch-headline").textContent).toBe("Last tool started: Read");
  });

  describe("the list's tab stop", () => {
    const stops = (): string[] =>
      [...document.querySelectorAll<HTMLElement>("[data-switch-row]")]
        .filter((e) => e.tabIndex === 0)
        .map((e) => e.getAttribute("data-term") ?? "");
    it("is the open terminal's row when it is visible, also after focus was on another row and left", () => {
      mount("b");
      expect(stops()).toEqual(["b"]);
      act(() => get("e").focus());
      expect(stops()).toEqual(["e"]);
      act(() => get("e").blur());
      expect(stops()).toEqual(["b"]);
    });

    it("is the open terminal's row also once it has ended: that one is not folded away with the others", () => {
      const { rerender } = mount("b");
      setData(fixtureTerms().map((t) => (t.id === "b" ? { ...t, pane_dead: true } : t)));
      rerender(tree("b"));
      expect(rowIds(screen.getByTestId("switch-ended"))).toContain("b");
      expect([folded("b"), folded("d")]).toEqual([false, true]);
      expect(stops()).toEqual(["b"]);
      // Another terminal is opened: it is one of the ended ones now.
      rerender(tree("a"));
      expect(folded("b")).toBe(true);
      expect(stops()).toEqual(["a"]);
    });

    it("is the button of the ended ones when no row is in sight, and the first of them once they are", () => {
      setData([mkTerm("d", { pane_dead: true }), mkTerm("f", { pane_dead: true })]);
      mount(null);
      expect(stops()).toEqual([]);
      expect(endedButton().tabIndex).toBe(0);
      fireEvent.click(endedButton());
      expect(endedButton().getAttribute("aria-expanded")).toBe("true");
      expect(stops()).toEqual([rowIds(screen.getByTestId("switch-ended"))[0]]);
      fireEvent.click(endedButton());
      expect(stops()).toEqual([]);
    });
  });

  describe("focus after a switch", () => {
    it("the focused row that is opened keeps the focus and its place", () => {
      const { rerender } = mount("b");
      const before = get("c");
      act(() => before.focus());
      rerender(tree("c"));
      expect(get("c")).toBe(before);
      expect(document.activeElement).toBe(before);
      expect(before.getAttribute("aria-current")).toBe("page");
    });

    it("with focus on another row of the column, focus moves to the newly open terminal's row", () => {
      const { rerender } = mount("b");
      act(() => get("b").focus());
      rerender(tree("a")); // a key switch ("[") while the old open row has focus
      expect(document.activeElement).toBe(get("a"));
    });

    it("a focused row that this tab holds, or lets go of, is the same row with the focus", () => {
      hold(["b"]);
      mount("b");
      const before = get("c");
      act(() => before.focus());
      act(() => hold(["b", "c"]));
      expect(get("c")).toBe(before);
      act(() => hold(["c"]));
      expect(get("c")).toBe(before);
      expect(document.activeElement).toBe(before);
    });

    it("focus outside the column is left where it is", () => {
      const outside = document.createElement("button");
      document.body.append(outside);
      try {
        const { rerender } = mount("b");
        outside.focus();
        rerender(tree("c"));
        expect(document.activeElement).toBe(outside);
        // Nothing focused at all: the switch does not pull focus into the column either.
        outside.blur();
        rerender(tree("a"));
        expect(document.activeElement).toBe(document.body);
      } finally {
        outside.remove();
      }
    });

    it("a change that is not a switch never moves focus", () => {
      const { rerender } = mount("b");
      act(() => get("e").focus());
      setData(fixtureTerms().map((t) => (t.id === "c" ? { ...t, state: "stalled" as const } : t)));
      rerender(tree("b"));
      expect(document.activeElement).toBe(get("e"));
    });
  });

  // Fixture: p1 has a (needs) and b (working); p2 has e (needs), c (working) and d (ended).
  describe("the terminals this tab holds", () => {
    /** The rows with a control that disconnects, in the list's order. */
    const heldIds = (): string[] =>
      rowIds(screen.getByTestId("hub-switcher")).filter((id) => get(id).parentElement?.querySelector('[data-testid="switch-disconnect"]') != null);
    const nameOf = (id: string): string => get(id).querySelector(".kb-hubsw__name")?.textContent ?? "";
    const closeOf = (id: string): HTMLElement => {
      const el = get(id).parentElement?.querySelector<HTMLElement>('[data-testid="switch-disconnect"]');
      if (!el) throw new Error(`no disconnect control for ${id}`);
      return el;
    };
    /** A real press: the button takes focus, then the click lands. */
    const press = (id: string): void => {
      act(() => closeOf(id).focus());
      fireEvent.click(closeOf(id));
    };

    it("stay in their place; there is no group for them", () => {
      hold(["c", "b"]);
      mount("b");
      expect(blocks()).toEqual([
        ["p1", ["a", "b"]],
        ["p2", ["e", "c"]],
      ]);
      expect(heldIds()).toEqual(["b", "c"]);
      expect(screen.queryByText("Open")).toBeNull();
      const current = screen.getAllByTestId("switch-row").filter((r) => r.getAttribute("aria-current") === "page");
      expect(current).toEqual([get("b")]);
    });

    it("no row has a disconnect control while fewer than two are held", () => {
      hold(["b"]);
      mount("b");
      expect(screen.queryByTestId("switch-disconnect")).toBeNull();
    });

    it("one that ended is with the ended ones and can be disconnected there; it is not counted as live", () => {
      hold(["d", "b"]);
      mount("b");
      expect(rowIds(screen.getByTestId("switch-ended"))).toEqual(["d"]);
      expect(heldIds()).toEqual(["b", "d"]);
      expect(screen.getByTestId("switch-tally").textContent).not.toContain("ended");
    });

    it("only their rows have a disconnect control, named for the terminal and outside the link", () => {
      hold(["c", "b"]);
      mount("b");
      expect(screen.getAllByTestId("switch-disconnect")).toHaveLength(2);
      expect(screen.getByRole("button", { name: `Disconnect ${nameOf("c")}` })).toBe(closeOf("c"));
      expect(closeOf("c").closest("a")).toBeNull();
    });

    it("the control is the tab stop after its own row and no other one is", () => {
      hold(["c", "b", "e"]);
      mount("b");
      const stops = (): string[] => ["c", "b", "e"].filter((id) => closeOf(id).tabIndex === 0);
      expect(stops()).toEqual(["b"]);
      act(() => get("e").focus());
      expect(stops()).toEqual(["e"]);
      // Focus on the control itself keeps its row the stop, so Shift+Tab goes back to that row.
      act(() => closeOf("c").focus());
      expect(stops()).toEqual(["c"]);
      expect(get("c").tabIndex).toBe(0);
    });

    it("disconnecting another terminal stays on this page; its row stays and has the focus", () => {
      hold(["c", "b", "e"]);
      mount("b");
      const order = rowIds(screen.getByTestId("hub-switcher"));
      press("c");
      expect(closedIds()).toEqual(["c"]);
      expect(heldIds()).toEqual(["b", "e"]);
      expect(document.activeElement).toBe(get("c"));
      // One terminal is left after this, so no row has the control any more.
      press("e");
      expect(heldIds()).toEqual([]);
      expect(document.activeElement).toBe(get("e"));
      expect(rowIds(screen.getByTestId("hub-switcher"))).toEqual(order);
      expect(screen.getByTestId("where").textContent).toBe("/terminals/b");
      expect(screen.getByTestId("where").getAttribute("data-nav")).toBe("POP");
    });

    it("disconnecting the terminal on screen opens the one looked at last, in place of this entry", () => {
      hold(["c", "b", "e"]);
      setLastShown("e");
      mount("b", fromHubState(2));
      press("b");
      expect(closedIds()).toEqual(["b"]);
      const where = screen.getByTestId("where");
      expect(where.textContent).toBe("/terminals/e");
      expect(where.getAttribute("data-nav")).toBe("REPLACE");
      expect(JSON.parse(where.getAttribute("data-state") ?? "null")).toEqual(fromHubState(2));
      expect(document.activeElement).toBe(get("e"));
    });

    it("focus that was not in the list is left alone", () => {
      hold(["c", "b", "e"]);
      mount("b");
      fireEvent.click(closeOf("c")); // a press that moved no focus
      expect(closedIds()).toEqual(["c"]);
      expect(document.activeElement).toBe(document.body);
    });

    it("a terminal that parks or falls asleep renders no row again; one that opens renders its own row only", () => {
      hold(["a", "b"]);
      mount("b");
      m.peek.mockClear();
      act(() => hold(["a", "b"], { asleep: true }));
      expect(m.peek).not.toHaveBeenCalled();
      act(() => hold(["a", "b", "c"]));
      expect(new Set(m.peek.mock.calls.map((call) => call[0]))).toEqual(new Set(["c"]));
      expect(heldIds()).toEqual(["a", "b", "c"]);
    });
  });

  it("empty state when there are no terminals", () => {
    setData([]);
    mount(null);
    expect(screen.getByTestId("switch-empty")).toBeTruthy();
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("0 need you");
    expect(screen.queryByTestId("switch-tally")).toBeNull();
  });

  it("Up/Down/Home/End move focus between rows (roving) and skip the ended ones that are folded away", () => {
    mount("b");
    // roving tabindex: the open row is the one tab stop
    expect(get("b").tabIndex).toBe(0);
    expect(get("a").tabIndex).toBe(-1);
    act(() => get("b").focus());
    fireEvent.keyDown(get("b"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(get("e"));
    fireEvent.keyDown(get("e"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(get("c"));
    fireEvent.keyDown(get("c"), { key: "ArrowDown" }); // d is folded away
    expect(document.activeElement).toBe(get("c"));
    fireEvent.keyDown(get("c"), { key: "ArrowUp" });
    expect(document.activeElement).toBe(get("e"));
    expect(get("e").tabIndex).toBe(0);
    expect(get("b").tabIndex).toBe(-1);
    fireEvent.keyDown(get("e"), { key: "Home" });
    expect(document.activeElement).toBe(get("a"));
    fireEvent.keyDown(get("a"), { key: "End" });
    expect(document.activeElement).toBe(get("c"));
  });

  describe("in a window of one project or group", () => {
    // As the app does it, before anything that makes a link.
    const at = (id: string | null, search: string) => {
      keepScope(id ? `/terminals/${id}` : "/terminals", search);
      return render(tree(id, null, search));
    };

    it("lists its terminals alone, also the ended ones, and counts them; every link keeps the choice", () => {
      at("c", "?project=p2");
      expect(blocks()).toEqual([["p2", ["e", "c"]]]);
      expect(rowIds(screen.getByTestId("switch-ended"))).toEqual(["d"]);
      expect(screen.getByTestId("switch-needs-count").textContent).toBe("1 needs you");
      expect(get("e").getAttribute("href")).toBe("/terminals/e?project=p2");
      expect(screen.getByTestId("hub-rail-all").getAttribute("href")).toBe("/terminals?project=p2");
      expect(screen.getByTestId("hub-rail-new").getAttribute("href")).toBe("/terminals?project=p2&launch=1&from=c");
    });

    it("a group: its terminals of every project under its one heading", () => {
      const G = "g_0123456789ab";
      setData(fixtureTerms().map((t) => (["a", "c"].includes(t.id) ? { ...t, group: G, group_name: "Fonts" } : t)));
      at("a", `?group=${G}`);
      expect(blocks()).toEqual([["Fonts", ["a", "c"]]]);
      expect(get("c").getAttribute("href")).toBe(`/terminals/c?group=${G}`);
    });

    it("a visitor from elsewhere has no row, and an empty choice says so", () => {
      const { unmount } = at("a", "?project=p2");
      expect(rowIds(screen.getByTestId("hub-switcher"))).toEqual(["e", "c", "d"]);
      expect(screen.queryAllByTestId("switch-row").some((r) => r.getAttribute("aria-current") === "page")).toBe(false);
      unmount();
      at("a", "?project=p3");
      expect(screen.getByTestId("switch-empty").textContent).toBe("No terminals in this window.");
    });

    it("disconnecting the one on screen never leads to one from elsewhere", () => {
      hold(["a", "b", "c", "e"]);
      setLastShown("a");
      at("c", "?project=p2");
      fireEvent.click(within(get("c").parentElement as HTMLElement).getByTestId("switch-disconnect"));
      expect(screen.getByTestId("where").textContent).toBe("/terminals?project=p2");
    });
  });
});
