// @vitest-environment jsdom
//
// TERMUI — the 44 px mini rail: what it still says about its terminal (state
// word and time, context, cost, background work, every tab's badge) and what
// its controls call back with. The rows come from a mocked `useSwitchRows`; the
// join itself has its own tests.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactElement } from "react";
import type { RunState, TermActivity } from "../../hub/runState";
import type { HubRow } from "../../hub/termHub";

const hub = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../../hub/useSwitchRows", () => ({ useSwitchRows: () => hub.rows }));

import { dismissJustAttached, noteAttached, resetJustAttached } from "../../files/justAttachedStore";
import { mkTerm } from "../../hub/switchTestKit";
import { TermRailContext } from "../context";
import type { RailTab, RailTabId } from "../registry";
import { MiniRail } from "./MiniRail";

const NOW_MS = 10_000_000;

function mkRow(id: string, run: RunState, a: Partial<TermActivity> = {}): HubRow {
  return {
    term: mkTerm(id),
    live: null,
    tier: "working",
    label: null,
    pinned: false,
    title: `Terminal ${id}`,
    titleSource: "native",
    project: "kb",
    needsSince: null,
    run,
    activity: {
      run,
      headline: "Working",
      source: "state",
      since: null,
      tool: null,
      model: null,
      branch: null,
      contextPct: null,
      costUsd: null,
      background: 0,
      exitCode: null,
      ...a,
    },
  };
}

const TABS: RailTab[] = [
  { id: "now", label: "Now", node: null },
  { id: "conversation", label: "Conversation", node: <div data-testid="conversation-body" /> },
  { id: "changes", label: "Changes", node: null },
  { id: "files", label: "Files", badge: 2, node: null },
  { id: "knowledge", label: "Knowledge", node: null },
  { id: "board", label: "Board", useBadge: () => 3, node: null },
  { id: "commands", label: "Commands", useBadge: () => 0, badge: 9, node: null },
];

const calls = { openTab: vi.fn<(id: RailTabId) => void>(), expand: vi.fn(), hide: vi.fn(), jump: vi.fn() };

function mini(termId = "t1"): ReactElement {
  return (
    <TermRailContext.Provider value={{ termId, harness: "claude" }}>
      <MiniRail
        id="rail-1"
        tabs={TABS}
        tabIcon={(id) => <svg data-icon={id} />}
        onOpenTab={calls.openTab}
        onExpand={calls.expand}
        onHide={calls.hide}
        onJump={calls.jump}
      />
    </TermRailContext.Provider>
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW_MS);
  hub.rows = [];
});
afterEach(() => {
  cleanup();
  resetJustAttached();
  vi.useRealTimers();
  for (const f of Object.values(calls)) f.mockReset();
});

describe("MiniRail", () => {
  it("Files has a mark, and says so, while a picture was just attached to this terminal", () => {
    render(mini());
    const files = screen.getByTestId("mini-tab-files");
    act(() => noteAttached("t2", [{ path: "/up/x.png", bytes: 1 }]));
    expect(screen.queryByTestId("mini-fresh")).toBeNull();
    act(() => noteAttached("t1", [{ path: "/up/a.png", bytes: 1 }]));
    expect(files.contains(screen.getByTestId("mini-fresh"))).toBe(true);
    expect(files.getAttribute("aria-label")).toBe("Open Files, 2 pending, a picture was just attached");
    expect(screen.getAllByTestId("mini-fresh")).toHaveLength(1);
    act(() => dismissJustAttached("t1"));
    expect(screen.queryByTestId("mini-fresh")).toBeNull();
    expect(files.getAttribute("aria-label")).toBe("Open Files, 2 pending");
  });

  it("is a named landmark carrying the rail's id", () => {
    render(mini());
    const rail = screen.getByTestId("term-rail-mini");
    expect(rail.tagName).toBe("ASIDE");
    expect(rail.getAttribute("aria-label")).toBe("Terminal panels, compact");
    expect(rail.id).toBe("rail-1");
  });

  it("shows this terminal's state as a mark, its word and the time in that state", () => {
    hub.rows = [mkRow("other", "idle"), mkRow("t1", "working", { since: NOW_MS / 1000 - 180 })];
    render(mini());
    const state = screen.getByTestId("mini-state");
    expect(state.getAttribute("data-run")).toBe("working");
    expect(state.tagName).toBe("DIV");
    expect(state.querySelector('.kb-statemark[data-state="working"][data-size="lg"]')).not.toBeNull();
    expect(within(state).getByText("working")).toBeTruthy();
    expect(within(state).getByText("3m")).toBeTruthy();
  });

  it("reads the row of its own terminal, not a neighbour's", () => {
    hub.rows = [mkRow("t1", "working"), mkRow("t2", "idle", { costUsd: 4 })];
    render(mini("t2"));
    expect(screen.getByTestId("mini-state").getAttribute("data-run")).toBe("idle");
    expect(screen.getByTestId("mini-cost").textContent).toBe("$4.00");
  });

  it("the elapsed time follows the clock", () => {
    hub.rows = [mkRow("t1", "idle", { since: NOW_MS / 1000 - 30 })];
    render(mini());
    expect(within(screen.getByTestId("mini-state")).getByText("now")).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(120_000);
    });
    expect(within(screen.getByTestId("mini-state")).getByText("2m")).toBeTruthy();
  });

  it("omits the elapsed time when the start is unknown, and every fact the daemon did not report", () => {
    hub.rows = [mkRow("t1", "ended")];
    render(mini());
    expect(screen.getByTestId("mini-state").textContent).toBe("ended");
    expect(screen.queryByTestId("mini-context")).toBeNull();
    expect(screen.queryByTestId("mini-cost")).toBeNull();
    expect(screen.queryByTestId("mini-background")).toBeNull();
  });

  it("draws context as a named ring with the number inside, then the cost and the background count", () => {
    hub.rows = [mkRow("t1", "working", { contextPct: 72, costUsd: 1.23, background: 2 })];
    render(mini());
    const ring = screen.getByRole("img", { name: "Context 72%" });
    expect(screen.getByTestId("mini-context").contains(ring)).toBe(true);
    expect(ring.getAttribute("data-tone")).toBe("warn");
    expect(ring.textContent).toBe("72");
    const cost = screen.getByTestId("mini-cost");
    expect(cost.textContent).toBe("$1.23");
    expect(cost.getAttribute("aria-label")).toBe("Cost $1.23");
    const bg = screen.getByTestId("mini-background");
    expect(bg.getAttribute("aria-label")).toBe("2 background tasks");
    expect(bg.textContent).toBe("2");
    expect(bg.querySelector("svg")).not.toBeNull();
  });

  it("before the terminal is listed it still offers expand, the tabs and hide, and no state", () => {
    render(mini());
    expect(screen.queryByTestId("mini-state")).toBeNull();
    expect(screen.getByTestId("term-rail-expand")).toBeTruthy();
    expect(screen.getByTestId("term-rail-hide")).toBeTruthy();
    expect(screen.getByTestId("mini-tab-now")).toBeTruthy();
  });

  it("stacks all seven tabs as named icon buttons in rail order, between expand and hide", () => {
    render(mini());
    const names = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual([
      "Expand panels",
      "Open Now",
      "Open Conversation",
      "Open Changes",
      "Open Files, 2 pending",
      "Open Knowledge",
      "Open Board, 3 pending",
      "Open Commands",
      "Hide panels",
    ]);
    expect(screen.queryByRole("tab")).toBeNull();
    expect(screen.getByTestId("mini-tab-files").querySelector('svg[data-icon="files"]')).not.toBeNull();
  });

  it("shows the badge the full tab shows: the live hook wins over the static count, and zero is no badge", () => {
    render(mini());
    expect(within(screen.getByTestId("mini-tab-board")).getByTestId("mini-badge-board").textContent).toBe("3");
    expect(within(screen.getByTestId("mini-tab-files")).getByTestId("mini-badge-files").textContent).toBe("2");
    expect(screen.queryByTestId("mini-badge-commands")).toBeNull();
    expect(screen.queryByTestId("mini-badge-now")).toBeNull();
  });

  it("mounts no tab body", () => {
    render(mini());
    expect(screen.queryByTestId("conversation-body")).toBeNull();
    expect(screen.queryByRole("tabpanel")).toBeNull();
  });

  it("a tab icon calls back with its id; expand and hide call theirs", () => {
    render(mini());
    fireEvent.click(screen.getByTestId("mini-tab-board"));
    fireEvent.click(screen.getByTestId("mini-tab-now"));
    expect(calls.openTab.mock.calls).toEqual([["board"], ["now"]]);
    expect(calls.expand).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(calls.expand).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(calls.hide).toHaveBeenCalledTimes(1);
    expect(calls.jump).not.toHaveBeenCalled();
  });

  it("a terminal that needs you turns the state block into the jump to its request", () => {
    hub.rows = [mkRow("t1", "needs", { since: NOW_MS / 1000 - 300 })];
    render(mini());
    const state = screen.getByTestId("mini-state");
    expect(state.tagName).toBe("BUTTON");
    expect(state.getAttribute("data-run")).toBe("needs");
    expect(within(state).getByText("needs you")).toBeTruthy();
    expect(within(state).getByText("5m")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Go to the request: needs you, 5m" })).toBe(state);
    fireEvent.click(state);
    expect(calls.jump).toHaveBeenCalledTimes(1);
    expect(calls.openTab).not.toHaveBeenCalled();
  });

  it("a working terminal's state block is not a control", () => {
    hub.rows = [mkRow("t1", "working")];
    render(mini());
    fireEvent.click(screen.getByTestId("mini-state"));
    expect(calls.jump).not.toHaveBeenCalled();
  });

  it("every state block is the run-state pill (its measured colours), keyed by data-run, with the mark in it", () => {
    for (const run of ["needs", "working", "stalled", "idle", "starting", "ended"] as const) {
      hub.rows = [mkRow("t1", run)];
      render(mini());
      const state = screen.getByTestId("mini-state");
      expect(state.classList.contains("kb-runbadge"), run).toBe(true);
      expect(state.getAttribute("data-run")).toBe(run);
      expect(state.querySelector(`.kb-statemark--${run}`), run).not.toBeNull();
      // It is not a second RunBadge component: one testid, the mini's own.
      expect(screen.queryByTestId("run-badge")).toBeNull();
      cleanup();
    }
  });
});
