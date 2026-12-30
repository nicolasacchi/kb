// @vitest-environment jsdom
//
// TERMUI — the 44 px mini rail: what it still says about its terminal (state
// word and time, context, cost, background work, every tab's badge) and what
// its controls call back with. The rows come from a mocked `useSwitchRows`; the
// join itself has its own tests.
import { NO_GROUP } from "../../groups/groupPlace";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactElement } from "react";
import type { PanelTab } from "@kb/ui/SidePanel";
import type { RunState, TermActivity } from "../../hub/runState";
import type { HubRow } from "../../hub/termHub";

const hub = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../../hub/useSwitchRows", () => ({ useSwitchRows: () => hub.rows }));

const conv = vi.hoisted(() => ({ data: undefined as unknown }));
vi.mock("../../../hooks/useConversation", () => ({ useConversation: () => conv }));
const check = vi.hoisted(() => ({ asks: true, boardAct: null as string | null }));
vi.mock("../../../hooks/useDispatch", () => ({ useBoardAsk: () => check.boardAct, readBoardAsk: async () => check.boardAct }));
vi.mock("../../attach/attach", () => ({ agentAsks: async () => check.asks }));
const info = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/toast", () => ({ toast: { info, ok: vi.fn(), err: vi.fn() } }));

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { LIVE_SESSIONS_KEY } from "../../../lib/liveSessionsKey";
import { LiveTerminal, MOUSE } from "../../focusTestKit";
import { mkLive } from "../../hub/switchTestKit";
import { dismissJustAttached, noteAttached, resetJustAttached } from "../../files/justAttachedStore";
import { mkTerm } from "../../hub/switchTestKit";
import { TermRailContext } from "../context";
import type { RailTabId } from "../registry";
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
    ...NO_GROUP,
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

const icon = (id: RailTabId): ReactElement => <svg data-icon={id} />;
const TABS: PanelTab<RailTabId>[] = [
  { id: "now", label: "Now", icon: icon("now") },
  { id: "conversation", label: "Conversation", icon: icon("conversation") },
  { id: "agents", label: "Agents", icon: icon("agents"), useBadge: () => 4, badgeWord: "running", badgeTone: "ok" },
  { id: "changes", label: "Changes", icon: icon("changes") },
  { id: "files", label: "Files", icon: icon("files"), badge: 2 },
  { id: "knowledge", label: "Knowledge", icon: icon("knowledge") },
  { id: "board", label: "Board", icon: icon("board"), useBadge: () => 3 },
  { id: "commands", label: "Commands", icon: icon("commands"), useBadge: () => 0, badge: 9 },
];

const calls = { openTab: vi.fn<(id: RailTabId) => void>(), expand: vi.fn(), hide: vi.fn(), jump: vi.fn() };

function mini(termId = "t1"): ReactElement {
  return (
    <TermRailContext.Provider value={{ termId, harness: "claude" }}>
      <MiniRail
        id="rail-1"
        tabs={TABS}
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
  conv.data = undefined;
  Object.assign(check, { asks: true, boardAct: null });
});
afterEach(() => {
  cleanup();
  info.mockReset();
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

  it("stacks all eight tabs as named icon buttons in rail order, between expand and hide", () => {
    render(mini());
    const names = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual([
      "Expand panels",
      "Open Now",
      "Open Conversation",
      "Open Agents, 4 running",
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
    expect(screen.queryByRole("tabpanel")).toBeNull();
  });

  it("a tab icon calls back with its id; expand and hide call theirs", () => {
    render(mini());
    fireEvent.click(screen.getByTestId("mini-tab-board"));
    fireEvent.click(screen.getByTestId("mini-tab-now"));
    fireEvent.click(screen.getByTestId("mini-tab-agents"));
    expect(calls.openTab.mock.calls).toEqual([["board"], ["now"], ["agents"]]);
    expect(calls.expand).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(calls.expand).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("term-rail-hide"));
    expect(calls.hide).toHaveBeenCalledTimes(1);
    expect(calls.jump).not.toHaveBeenCalled();
  });

  describe("a terminal that needs you", () => {
    const since = NOW_MS / 1000 - 300;
    const row = (over: Record<string, unknown> = {}) => mkLive("s1", { term: "t1", state: "working", blocked: true, blocked_since_unix: since, ...over });
    const press = async (live: ReturnType<typeof row>): Promise<HTMLElement> => {
      hub.rows = [{ ...mkRow("t1", "needs", { since }), live }];
      const qc = new QueryClient();
      qc.setQueryData(LIVE_SESSIONS_KEY, [live]);
      render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            {mini()}
            <LiveTerminal id="t1" />
          </MemoryRouter>
        </QueryClientProvider>,
      );
      const state = screen.getByTestId("mini-state");
      state.focus();
      await act(async () => {
        fireEvent.click(state, MOUSE);
        for (let i = 0; i < 25; i += 1) await Promise.resolve();
      });
      return state;
    };
    const captured = {
      kind: "ok",
      kb: "k",
      conversation: { capture_gen: `${since + 1}-1`, rows: [{ id: "t-1", asks: [{ kind: "ask", q: "Which one?", options: [], answer: null, pending: true }] }] },
    };

    it("turns the state block into the way to the question: the terminal gets the keyboard", async () => {
      const state = await press(row());
      expect(state.tagName).toBe("BUTTON");
      expect(state.getAttribute("data-run")).toBe("needs");
      expect(within(state).getByText("needs you")).toBeTruthy();
      expect(within(state).getByText("5m")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Go to the request: needs you, 5m" })).toBe(state);
      expect(document.activeElement).toBe(screen.getByTestId("input-t1"));
      expect(calls.jump).not.toHaveBeenCalled();
      expect(calls.openTab).not.toHaveBeenCalled();
    });

    it("a captured question is shown in the conversation; a permission never is", async () => {
      conv.data = captured;
      await press(row());
      expect(calls.jump).toHaveBeenCalledTimes(1);
      cleanup();
      await press(row({ request: { kind: "permission", tool: "Bash", summary: "ls" } }));
      expect(calls.jump).toHaveBeenCalledTimes(1);
      expect(document.activeElement).toBe(screen.getByTestId("input-t1"));
    });

    it("after the answer it opens nothing and says so", async () => {
      conv.data = captured;
      check.asks = false;
      await press(row());
      expect(calls.jump).not.toHaveBeenCalled();
      expect(info).toHaveBeenCalledExactlyOnceWith("Already answered");
    });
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
