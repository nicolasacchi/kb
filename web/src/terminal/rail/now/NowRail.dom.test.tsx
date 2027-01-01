// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
const cardMock = vi.hoisted(() => ({ card: null as unknown, sids: [] as string[] }));
const convMock = vi.hoisted(() => ({ data: undefined as unknown, calls: [] as unknown[] }));
const detailMock = vi.hoisted(() => ({ detail: null as unknown }));
const boardMock = vi.hoisted(() => ({ board: null as unknown, error: null as string | null, slates: [] as unknown[], retry: vi.fn() }));
const termsMock = vi.hoisted(() => ({ terms: [] as unknown[], isError: false }));
const pulseMock = vi.hoisted(() => ({ series: null as unknown, sids: [] as (string | undefined)[] }));

vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: live.rows, loading: false }) }));
vi.mock("../../../hooks/useSessionCard", () => ({ useSessionCard: (sid: string) => (cardMock.sids.push(sid), { card: cardMock.card, loading: false, error: null }) }));
vi.mock("../../../hooks/useConversation", () => ({
  useConversation: (sid: string | undefined) => {
    convMock.calls.push(sid);
    return { data: convMock.data };
  },
}));
vi.mock("../../../hooks/useSessionHead", () => ({ useSessionHead: () => ({ detail: detailMock.detail, loading: false }) }));
vi.mock("../../../hooks/useSlates", () => ({
  SPA_PROV: { harness: "spa", origin: "human" },
  useSlateBoard: () => ({ board: boardMock.board ?? undefined, updatedAt: 1_700_000_000_000, loading: false, error: boardMock.error, retry: boardMock.retry }),
  useSlates: () => ({ slates: boardMock.slates, loading: false }),
  useSlateWrite: () => vi.fn(),
}));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: termsMock.terms, isLoading: false, isError: termsMock.isError }) }));
// The browser of the agent has its own test (`../../browser/BrowserDoor.dom.test.tsx`).
vi.mock("../../../hooks/useArtifactHost", () => ({ useIdentity: () => null, useArtifactHostSuffix: () => "" }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => false }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirm: () => async () => true }));
vi.mock("../../prompts/usePrompts", () => ({
  useTermPrompts: () => ({ data: { project: "demo", rev: 0, items: [] }, isError: false }),
  usePromptActions: () => ({ add: vi.fn(), patch: vi.fn(), remove: vi.fn(), current: vi.fn(), refetch: vi.fn() }),
}));
vi.mock("../../../hooks/useNowTick", () => ({ useNowTick: () => 1_700_000_000_000 }));
vi.mock("../../pulse/usePulse", () => ({
  usePulse: (sid: string | undefined) => {
    pulseMock.sids.push(sid);
    return pulseMock.series;
  },
}));

import { forgetProjectHere, setProjectHere } from "../../../lib/projectHere";
import { LiveTerminal, MOUSE } from "../../focusTestKit";
import { NowRail } from "./NowRail";
import { useNowBadge } from "./useNowBadge";
import { TermRailContext } from "../context";
import { __resetMarks, setMarks } from "../../notify/attention";
import { board, card as slateCard, who } from "./boardRows.testkit";
import { stubAgents, wire } from "../../agents/agentsFixture.testutil";

const NOW = 1_700_000_000;
const SID = "sid-1";
const ASK = slateCard(5, "ask", { to: "you", waits_for_you: true, line: "question for you" });

function Loc() {
  return <span data-testid="loc">{useLocation().pathname}</span>;
}

function wrap(sid: string | undefined) {
  return ({ children }: { children: ReactNode }) => (
    <MemoryRouter>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid }}>
        {children}
        <Loc />
      </TermRailContext.Provider>
    </MemoryRouter>
  );
}

const liveRow = (over: Record<string, unknown> = {}) => ({
  session_id: SID,
  harness: "claude",
  state: "working",
  blocked: false,
  since_unix: NOW - 10,
  ...over,
});

const term = (id: string, over: Record<string, unknown> = {}) => ({ id, harness: "claude", cwd: "/work/proj", pane_dead: false, started_unix: NOW - 100, ...over });

const fullCard = (over: Record<string, unknown> = {}) => ({
  outcome: { available: true, last_assistant_text: "Final answer text" },
  children: { available: true, total: 2 },
  stats: {
    available: true,
    model: "claude-opus-4-8",
    stats: {
      input_tokens: 10, output_tokens: 20, cache_read_tokens: 30, cache_write_tokens: 40, cache_hit_ratio: 0.5,
      turns: 2, tool_calls: 3, assistant_messages: 4, usage_conflicts: 0, usage_schema_unknown: 0,
      context_tokens: 20000, cost_usd: null, cost_reported_at: null,
      time: { wall_secs: 100, active_secs: 50, turns_timed: 1, turn_mean_secs: 5, turn_median_secs: 5, turn_max_secs: 9, turn_source: "timestamps", wait_secs: null, wait_gaps: 0, wait_median_secs: null, wait_gaps_excluded: 0, pending_ask: false, clock_regressions: 0 },
    },
  },
  ...over,
});

beforeEach(() => {
  live.rows = [liveRow({ last_tool: "Edit", last_tool_at: NOW - 5, status: { model: "claude-opus-4-8" } })];
  cardMock.card = fullCard();
  convMock.data = undefined;
  convMock.calls = [];
  detailMock.detail = { project_slug: "demo" };
  boardMock.board = board({ ask: [ASK] });
  boardMock.error = null;
  boardMock.slates = [];
  boardMock.retry.mockClear();
  termsMock.terms = [term("t1"), term("t2", { harness: "omp" })];
  termsMock.isError = false;
  pulseMock.series = null;
  pulseMock.sids = [];
  __resetMarks();
});
afterEach(cleanup);

describe("NowRail", () => {
  it("renders every section with its freshness label, in order", () => {
    render(<NowRail />, { wrapper: wrap(SID) });
    const ids = ["activity", "answer", "siblings", "stats"];
    const secs = screen.getAllByTestId(/^now-sec-/).map((e) => e.getAttribute("data-testid"));
    expect(secs).toEqual(ids.map((i) => `now-sec-${i}`));
    for (const i of ids) expect(screen.getByTestId(`now-fresh-${i}`).textContent).not.toBe("");
    expect(screen.getByTestId("now-fresh-answer").textContent).toBe("as of last capture");
    expect(screen.getByTestId("now-answer").textContent).toBe("Final answer text");
    expect(screen.getByTestId("now-last-tool").textContent).toContain("Edit");
    expect(screen.getByTestId("agents-line").textContent).toBe("Agents: 2 in the last save");
    // The questions stand above all of it, the notes between the other sessions and the numbers.
    const order = [...screen.getByTestId("now-rail").children].map((e) => e.getAttribute("data-testid")).filter((id) => id !== null);
    expect(order).toEqual(["now-questions", "now-pulse", "now-sec-activity", "now-sec-answer", "now-sec-siblings", "now-notes", "now-sec-stats", "now-queue"]);
    expect(screen.getByTestId("now-q-text").textContent).toBe("question for you");
    expect(within(screen.getByTestId("now-stats")).getByText(/Context/)).toBeTruthy();
    expect(screen.queryByTestId("now-sec-needs")).toBeNull();
  });

  it("a verified session leads with its pulse, drawn from the row, the card and the observed history", () => {
    live.rows = [liveRow({ status: { model: "claude-opus-4-8", context_pct: 42 } })];
    pulseMock.series = {
      since: NOW - 600,
      spans: [{ run: "working", from: NOW - 600, to: NOW }],
      ctx: [],
      cost: [],
      tools: [{ name: "Bash", at: NOW - 120 }],
    };
    boardMock.board = board();
    render(<NowRail />, { wrapper: wrap(SID) });
    const pulse = screen.getByTestId("now-pulse");
    // Without a question nothing of it takes room above the pulse.
    expect(screen.getByTestId("now-questions").className).toBe("kb-nowq2__none");
    expect(screen.getByTestId("now-rail").children[1]).toBe(pulse);
    expect(pulseMock.sids.length).toBeGreaterThan(0);
    expect(pulseMock.sids.every((s) => s === SID)).toBe(true);
    const blocks = [...pulse.querySelectorAll('[data-testid^="pulse-"]')].map((e) => e.getAttribute("data-testid"));
    for (const id of ["ribbon", "context", "time", "tokens", "turns", "tools"]) expect(blocks).toContain(`pulse-${id}`);
    // The harness reported no cost, live or captured.
    expect(blocks).not.toContain("pulse-cost");
    expect(screen.getByTestId("pulse-shares").textContent).toBe("working 100%");
    expect(screen.getByRole("img", { name: "Context 42%" })).toBeTruthy();
    expect(screen.getByTestId("pulse-tools-last").textContent).toBe("Last tool started: Bash, 2m ago");
    // The textual sections are all still there, after the pulse and in their order.
    const secs = screen.getAllByTestId(/^now-sec-/);
    expect(secs.map((e) => e.getAttribute("data-testid"))).toEqual(
      ["activity", "answer", "siblings", "stats"].map((i) => `now-sec-${i}`),
    );
    expect(pulse.compareDocumentPosition(secs[0]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(pulse.querySelector('[data-testid^="now-sec-"]')).toBeNull();
  });

  it("with no history yet the pulse still draws what the capture holds", () => {
    render(<NowRail />, { wrapper: wrap(SID) });
    const blocks = [...screen.getByTestId("now-pulse").querySelectorAll('[data-testid^="pulse-"]')].map((e) => e.getAttribute("data-testid"));
    expect(blocks).toEqual(expect.arrayContaining(["pulse-time", "pulse-tokens", "pulse-turns"]));
    expect(screen.queryByTestId("pulse-ribbon")).toBeNull();
    expect(screen.queryByTestId("pulse-empty")).toBeNull();
  });

  it("a session that has reported nothing shows the pulse's one muted line", () => {
    live.rows = [];
    cardMock.card = null;
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(within(screen.getByTestId("now-pulse")).getByTestId("pulse-empty").textContent).toBe("Charts fill in as this session reports");
  });

  it("BINDFIX: a presumed session gets no pulse (the sections still render under the caption)", () => {
    pulseMock.series = { since: NOW - 600, spans: [{ run: "working", from: NOW - 600, to: NOW }], ctx: [], cost: [], tools: [] };
    const guess = ({ children }: { children: ReactNode }) => (
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, presumed: true }}>{children}</TermRailContext.Provider>
      </MemoryRouter>
    );
    render(<NowRail />, { wrapper: guess });
    expect(screen.queryByTestId("now-pulse")).toBeNull();
    expect(pulseMock.sids).toEqual([]);
    expect(screen.getByTestId("now-sec-activity")).toBeTruthy();
    expect(screen.getByTestId("now-sec-stats")).toBeTruthy();
  });

  it("no agents in the last save and none now: no line of them", () => {
    cardMock.card = fullCard({ children: { available: true, total: 0, items: [] } });
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("agents")).toBeNull();
  });

  it("the board is one press away at the end; a closed one says so and has no questions and no notes", () => {
    const { unmount } = render(<NowRail />, { wrapper: wrap(SID) });
    const door = screen.getByTestId("now-board");
    expect([door.textContent, door.getAttribute("href")]).toEqual(["Everything on the board", "/slates/demo"]);
    expect(screen.getByTestId("now-rail").lastElementChild?.contains(door)).toBe(true);
    unmount();
    boardMock.slates = [{ slug: "demo", closed: true }];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-board").textContent).toBe("Everything on the board (closed)");
    expect([screen.queryByTestId("now-q"), screen.queryByTestId("now-notes")]).toEqual([null, null]);
  });

  it("no board yet: the first note can be written, and no board is offered", () => {
    boardMock.board = null;
    boardMock.error = 'slate-unknown: no slate "demo"';
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-note-add").textContent).toBe("+ Note for all agents");
    expect(screen.queryByTestId("now-board")).toBeNull();
    expect(screen.queryByTestId("now-board-unreadable")).toBeNull();
  });

  it("a board that cannot be read says so once, at the end, and reads again on a press", () => {
    boardMock.board = null;
    boardMock.error = "TypeError: Failed to fetch";
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-board-unreadable").textContent).toContain("Could not read the board.");
    expect(screen.queryByTestId("now-notes")).toBeNull();
    fireEvent.click(screen.getByTestId("now-board-retry"));
    expect(boardMock.retry).toHaveBeenCalledOnce();
  });

  it("a question of a session that has a row here stands in its own terminal; the row says so", () => {
    termsMock.terms = [term("t1"), term("t2", { harness: "omp", session_id: "sid-2" })];
    boardMock.board = board({ ask: [slateCard(5, "ask", { to: "you", waits_for_you: true, who: who({ session_id: "sid-2" }) })] });
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("now-q")).toBeNull();
    expect(screen.getByTestId("now-sibling-line").textContent).toMatch(/question/i);
  });

  it("shows the needs-you section with the pending question only when blocked", () => {
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90, detail_reason: "reason text" })];
    convMock.data = {
      kind: "ok",
      kb: "k",
      conversation: {
        capture_gen: `${NOW}-2`,
        rows: [{ asks: [{ kind: "ask", q: "Pick one?", options: [], answer: null, pending: true }] }],
      },
    };
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-text").textContent).toBe("Pick one?");
    expect(screen.getByTestId("now-needs-age").textContent).toContain("1m ago");
    // The conversation is read only while blocked.
    expect(convMock.calls.at(-1)).toBe(SID);
  });

  it("shows a permission as the card says it, without answers", () => {
    const request = { kind: "permission", tool: "Bash", summary: "Run cargo test" };
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90, request })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-body").textContent).toMatch(/^Permission needed 1m agoClaude wants to run a command.*Run cargo test/);
    expect(screen.getByTestId("now-needs-text").textContent).toBe("Run cargo test");
    expect(within(screen.getByTestId("perm-card")).queryAllByRole("button")).toEqual([]);
  });

  it("says \"Waiting for you\" once when nothing else is known", () => {
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90 })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-body").textContent).toBe("Waiting for you 1m ago");
  });

  it("says when kb is not sure, and how many more wait", () => {
    const request = { kind: "permission", tool: "Bash", summary: "Run cargo test" };
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90, request, asks_unsure: true, asks_more: 2 })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-body").textContent).toMatch(/^May still be waiting for you and 2 more 1m agoClaude wants to run a command.*Run cargo test/);
  });

  it("does not read the conversation while the session is not blocked", () => {
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(convMock.calls.every((c) => c === undefined)).toBe(true);
  });

  it("renders hostile strings as text, never markup", () => {
    const evil = '<img src=x onerror="alert(1)">';
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 5, detail_reason: evil, last_line: evil, last_tool: evil })];
    cardMock.card = fullCard({ outcome: { available: true, last_assistant_text: evil } });
    boardMock.board = board({ ask: [{ ...ASK, line: evil }] });
    termsMock.terms = [term("t1"), term("t2", { harness: evil })];
    const { container } = render(<NowRail />, { wrapper: wrap(SID) });
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("now-needs-text").textContent).toBe(evil);
    expect(screen.getByTestId("now-answer").textContent).toBe(evil);
    expect(screen.getByTestId("now-q-text").textContent).toBe(evil);
    const sib = screen.getByTestId("now-sibling");
    expect(sib.textContent).toContain(evil);
    expect(sib.querySelector("img")).toBeNull();
  });

  it("an unbound terminal shows the calm state, still lists siblings, and never fetches a card", () => {
    cardMock.card = null;
    cardMock.sids = [];
    render(<NowRail />, { wrapper: wrap(undefined) });
    // useSessionCard is `enabled: !!sid` (hooks/useSessionCard.ts), so an empty
    // sid is the no-fetch contract; the hook is asserted to receive nothing else.
    expect(cardMock.sids.length).toBeGreaterThan(0);
    expect(cardMock.sids.every((x) => x === "")).toBe(true);
    expect(screen.getByText("Not linked to a session yet")).toBeTruthy();
    expect(screen.queryByTestId("now-sec-activity")).toBeNull();
    expect(screen.getByTestId("now-sec-siblings")).toBeTruthy();
    expect(screen.queryByTestId("now-pulse")).toBeNull();
    expect(pulseMock.sids).toEqual([]);
  });

  it("a sibling shows its attention mark and a click navigates to that terminal", () => {
    setMarks({ t2: { asks: true, finishedUnseen: false } });
    render(<NowRail />, { wrapper: wrap(SID) });
    const sib = screen.getByTestId("now-sibling");
    expect(sib.getAttribute("data-mark")).toBe("asks");
    fireEvent.click(sib);
    expect(screen.getByTestId("loc").textContent).toBe("/terminals/t2");
  });

  it("a press on a sibling gives its terminal the keyboard; Enter on it does not", () => {
    render(
      <>
        <NowRail />
        <LiveTerminal id="t2" />
      </>,
      { wrapper: wrap(SID) },
    );
    const sib = screen.getByTestId("now-sibling");
    act(() => sib.focus());
    fireEvent.click(sib);
    expect(document.activeElement).toBe(sib);
    fireEvent.click(sib, MOUSE);
    expect(document.activeElement).toBe(screen.getByTestId("input-t2"));
  });

  it("a sibling's name sets its own direction; what the title bar says of the session is not said again", () => {
    live.rows = [liveRow({ status: { model: "claude-opus-4-8", branch: "main" } })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-sibling").querySelector(".kb-nowrail__sibtitle")?.getAttribute("dir")).toBe("auto");
    expect(screen.queryByRole("region", { name: "Status" })).toBeNull();
    expect(screen.getByTestId("now-rail").textContent).not.toContain("claude-opus-4-8");
  });

  it("hides the siblings section when the terminal list is unreadable", () => {
    termsMock.isError = true;
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("now-sec-siblings")).toBeNull();
  });

  it("mounts the prompt queue in the seam RAILNOW reserved (last section, visible)", () => {
    const { container } = render(<NowRail />, { wrapper: wrap(SID) });
    const seam = container.querySelector('[data-testid="now-queue"]') as HTMLElement;
    expect(seam.getAttribute("data-seam")).toBe("pqui");
    expect(seam.hidden).toBe(false);
    expect(seam.textContent).toContain("Prompt queue");
    expect(seam.textContent).toContain("synced by the daemon");
    // After it only the way to the board.
    expect(seam.nextElementSibling).toBe(container.querySelector('[data-testid="now-rail"]')?.lastElementChild);
    expect(seam.nextElementSibling?.contains(screen.getByTestId("now-board"))).toBe(true);
  });

  it("shows no cost for a session whose harness reported none", () => {
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(document.querySelector('[data-stat="cost"]')).toBeNull();
  });

  it("shows a captured Claude cost with its as-reported source", () => {
    const base = fullCard() as { stats: { stats: Record<string, unknown> } };
    cardMock.card = fullCard({
      stats: { ...base.stats, stats: { ...base.stats.stats, cost_usd: 1.25, cost_reported_at: "2026-01-01T00:01:10Z" } },
    });
    render(<NowRail />, { wrapper: wrap(SID) });
    const cell = document.querySelector('[data-stat="cost"]');
    expect(cell?.textContent).toContain("$1.25");
    expect(cell?.textContent).toContain("as reported at");
  });
});

describe("AGENTSUI: the agents in the Activity section", () => {
  const openTab = vi.fn();
  /** The rail with a query client, which the agents poll needs; every other hook is mocked above. */
  const mount = (presumed = false) => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, openTab, ...(presumed ? { presumed } : {}) }}>
            <NowRail />
          </TermRailContext.Provider>
        </MemoryRouter>
      </QueryClientProvider>,
    );
  };
  const settle = () => act(async () => void (await new Promise((r) => setTimeout(r, 30))));
  const list = (name: string) => ({ ...wire(name), session_id: SID });
  beforeEach(() => openTab.mockClear());
  afterEach(() => vi.unstubAllGlobals());

  it("one line takes the place of the agents' number and opens the Agents tab; no list of subagents is left", async () => {
    live.rows = [liveRow({ background: { agent: 5, shell: 1, other: 0 } })];
    stubAgents({ list: list("workflow-open") });
    mount();
    await waitFor(() => expect(screen.getByTestId("agents-line").textContent).toBe("Agents: 5 running \u00b7 1 failed \u00b7 2 finished"));
    const line = screen.getByTestId("agents-line");
    expect(screen.getByTestId("now-sec-activity").contains(line)).toBe(true);
    expect(screen.getByTestId("now-background").textContent).toBe("Background: 1 shell");
    expect(screen.getByTestId("now-rail").textContent).not.toMatch(/subagent/i);
    fireEvent.click(line);
    expect(openTab.mock.calls).toEqual([["agents", line]]);
    expect(screen.queryByTestId("agents-list")).toBeNull();
  });

  it("the line stays for agents that ended long ago", async () => {
    stubAgents({ list: list("workflow-completed") });
    mount();
    await waitFor(() => expect(screen.getByTestId("agents-line").textContent).toBe("Agents: 2 failed \u00b7 5 finished"));
  });

  it("a daemon without the route: the number stays as it was, and the last save has its line", async () => {
    live.rows = [liveRow({ background: { agent: 2, shell: 0, other: 0 } })];
    const d = stubAgents({ list: null });
    mount();
    await settle();
    expect(d.asked).toHaveLength(1);
    expect(screen.getByTestId("agents-line").textContent).toBe("Agents: 2 in the last save");
    expect(screen.getByTestId("now-background").textContent).toBe("Background work running");
  });

  it("a guessed session is not asked about", async () => {
    const d = stubAgents({ list: list("workflow-open") });
    mount(true);
    await settle();
    expect(d.asked).toEqual([]);
  });
});

describe("useNowBadge", () => {
  it("counts the questions of the board beside the session that waits, and one that does both once", () => {
    const n = () => renderHook(() => useNowBadge(), { wrapper: wrap(SID) }).result.current;
    expect(n()).toBe(1);
    live.rows = [liveRow({ blocked: true })];
    expect(n()).toBe(2);
    boardMock.board = board({ ask: [{ ...ASK, who: who({ session_id: SID }) }] });
    expect(n()).toBe(1);
    boardMock.slates = [{ slug: "demo", closed: true }];
    live.rows = [liveRow()];
    expect(n()).toBeUndefined();
  });

  it("is 1 only while the bound session is blocked", () => {
    boardMock.board = board();
    live.rows = [liveRow({ blocked: true })];
    const on = renderHook(() => useNowBadge(), { wrapper: wrap(SID) });
    expect(on.result.current).toBe(1);
    live.rows = [liveRow()];
    const off = renderHook(() => useNowBadge(), { wrapper: wrap(SID) });
    expect(off.result.current).toBeUndefined();
    const unbound = renderHook(() => useNowBadge(), { wrapper: wrap(undefined) });
    expect(unbound.result.current).toBeUndefined();
  });

  it("BINDFIX: a presumed session never earns a badge, even while blocked", () => {
    boardMock.board = board();
    live.rows = [liveRow({ blocked: true })];
    const guess = ({ children }: { children: ReactNode }) => (
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, presumed: true }}>{children}</TermRailContext.Provider>
      </MemoryRouter>
    );
    expect(renderHook(() => useNowBadge(), { wrapper: guess }).result.current).toBeUndefined();
  });
});

describe("the documents of the project", () => {
  afterEach(() => act(forgetProjectHere));
  const at = { place: "terminal:t1", onPage: true, project: "garden", label: "garden", corpora: ["plans"], outside: [] };

  it("are one press away, at the end where nothing moves for them", () => {
    setProjectHere(at);
    render(<NowRail />, { wrapper: wrap(SID) });
    const link = screen.getByTestId("now-project-docs");
    expect([link.textContent, link.getAttribute("href")]).toEqual(["Documents of garden", "/?kb=plans"]);
    // The queue, the documents, the board.
    expect(screen.getByTestId("now-queue").nextElementSibling?.contains(link)).toBe(true);
    expect(screen.getByTestId("now-rail").lastElementChild?.contains(screen.getByTestId("now-board"))).toBe(true);
  });

  it("are not offered beside another terminal, or without a corpus", () => {
    setProjectHere({ ...at, place: "terminal:t9" });
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("now-project-docs")).toBeNull();
    act(() => setProjectHere({ ...at, corpora: [] }));
    expect(screen.queryByTestId("now-project-docs")).toBeNull();
  });
});
