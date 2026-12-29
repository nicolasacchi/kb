// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
const cardMock = vi.hoisted(() => ({ card: null as unknown, sids: [] as string[] }));
const convMock = vi.hoisted(() => ({ data: undefined as unknown, calls: [] as unknown[] }));
const detailMock = vi.hoisted(() => ({ detail: null as unknown }));
const boardMock = vi.hoisted(() => ({ board: null as unknown }));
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
vi.mock("../../../hooks/useSlates", () => ({ useSlateBoard: () => ({ board: boardMock.board, loading: false, error: null }) }));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: termsMock.terms, isLoading: false, isError: termsMock.isError }) }));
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

import { LiveTerminal, MOUSE } from "../../focusTestKit";
import { NowRail } from "./NowRail";
import { useNowBadge } from "./useNowBadge";
import { TermRailContext } from "../context";
import { __resetMarks, setMarks } from "../../notify/attention";
import { board, card as slateCard } from "../board/boardRows.testkit";
import { stubAgents, wire } from "../../agents/agentsFixture.testutil";

const NOW = 1_700_000_000;
const SID = "sid-1";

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
  boardMock.board = board({ ask: [slateCard(5, "ask", { to: "you", line: "question for you" })] });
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
    const ids = ["activity", "status", "answer", "asks", "siblings", "stats"];
    const secs = screen.getAllByTestId(/^now-sec-/).map((e) => e.getAttribute("data-testid"));
    expect(secs).toEqual(ids.map((i) => `now-sec-${i}`));
    for (const i of ids) expect(screen.getByTestId(`now-fresh-${i}`).textContent).not.toBe("");
    expect(screen.getByTestId("now-fresh-answer").textContent).toBe("as of last capture");
    expect(screen.getByTestId("now-answer").textContent).toBe("Final answer text");
    expect(screen.getByTestId("now-last-tool").textContent).toContain("Edit");
    expect(screen.getByTestId("now-subagents").textContent).toContain("2");
    expect(screen.getByTestId("now-asks-count").textContent).toContain("1 open ask");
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
    render(<NowRail />, { wrapper: wrap(SID) });
    const pulse = screen.getByTestId("now-pulse");
    expect(screen.getByTestId("now-rail").firstElementChild).toBe(pulse);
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
      ["activity", "status", "answer", "asks", "siblings", "stats"].map((i) => `now-sec-${i}`),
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

  it("NOWSUB: the subagents line is a collapsed read-only disclosure; rows are text and opening fetches nothing", () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    const kid = (i: number, over: Record<string, unknown> = {}) => ({
      session_id: `kid-${i}`, display_name: `agent ${i}`, started_at: i, ended_at: i + 1, harness: "claude",
      files_edited_count: 1, tool_calls: 4, error_count: 0, ...over,
    });
    cardMock.card = fullCard({
      children: {
        available: true,
        total: 5,
        items: [kid(1, { error_count: 2 }), kid(2, { ended_at: 0, display_name: "<img src=x onerror=alert(1)>" })],
      },
    });
    render(<NowRail />, { wrapper: wrap(SID) });
    const sum = screen.getByTestId("now-subagents");
    expect(sum.textContent).toBe("Subagents: 5");
    const details = sum.closest("details")!;
    expect(details.open).toBe(false);
    fireEvent.click(sum);
    const rows = screen.getAllByTestId("now-subagent-row");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByTestId("now-subagent-errors").textContent).toBe("2 errors");
    expect(rows[1].getAttribute("data-state")).toBe("no end recorded");
    expect(rows[1].textContent).toContain("<img src=x onerror=alert(1)>");
    expect(screen.getByTestId("now-subagent-list").querySelector("img, a, button")).toBeNull();
    expect(screen.getByTestId("now-subagents-more").textContent).toBe("and 3 more (not listed)");
    expect(fetchSpy).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("NOWSUB: total > 0 with no listed items still names the unlisted count", () => {
    cardMock.card = fullCard({ children: { available: true, total: 3, items: [] } });
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-subagents").textContent).toBe("Subagents: 3");
    expect(screen.getByTestId("now-subagents-more").textContent).toContain("and 3 more (not listed)");
  });

  it("NOWSUB: no children renders no subagents line", () => {
    cardMock.card = fullCard({ children: { available: true, total: 0, items: [] } });
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("now-subagents")).toBeNull();
    expect(screen.queryByTestId("now-subagent-list")).toBeNull();
  });

  it("Open in Board selects the board tab through the rail's selectTab seam; no seam, no button", () => {
    const selectTab = vi.fn();
    const seam = ({ children }: { children: ReactNode }) => (
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, selectTab }}>{children}</TermRailContext.Provider>
      </MemoryRouter>
    );
    const { unmount } = render(<NowRail />, { wrapper: seam });
    // VIS2: the link sits on the section's header row, not in the body as a card.
    const link = screen.getByTestId("now-open-board");
    expect(link.closest(".kb-nowrail__sechead")).not.toBeNull();
    expect(link.className).toBe("kb-nowrail__link");
    expect(link.closest('[data-testid="now-sec-asks"]')?.querySelector(".kb-nowrail__sib")).toBeNull();
    fireEvent.click(link);
    expect(selectTab).toHaveBeenCalledExactlyOnceWith("board");
    unmount();
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.queryByTestId("now-open-board")).toBeNull();
    expect(screen.getByTestId("now-asks-count").textContent).toContain("Open the Board tab to answer.");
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

  it("shows the pending request under its kind and tool", () => {
    const request = { kind: "permission", tool: "Bash", summary: "Run cargo test" };
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90, request })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-body").textContent).toBe("Permission needed Bash 1m agoRun cargo test");
  });

  it("says \"Waiting for you\" once when nothing else is known", () => {
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 90 })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-needs-body").textContent).toBe("Waiting for you 1m ago");
  });

  it("does not read the conversation while the session is not blocked", () => {
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(convMock.calls.every((c) => c === undefined)).toBe(true);
  });

  it("renders hostile strings as text, never markup", () => {
    const evil = '<img src=x onerror="alert(1)">';
    live.rows = [liveRow({ blocked: true, blocked_since_unix: NOW - 5, detail_reason: evil, last_line: evil, last_tool: evil })];
    cardMock.card = fullCard({ outcome: { available: true, last_assistant_text: evil } });
    boardMock.board = board({ ask: [slateCard(5, "ask", { to: "you", line: evil })] });
    termsMock.terms = [term("t1"), term("t2", { harness: evil })];
    const { container } = render(<NowRail />, { wrapper: wrap(SID) });
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("now-needs-text").textContent).toBe(evil);
    expect(screen.getByTestId("now-answer").textContent).toBe(evil);
    expect(screen.getByTestId("now-ask").textContent).toBe(evil);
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

  it("a sibling's name and a branch chip set their own direction; a status chip says what it is in text, not only in its tooltip", () => {
    live.rows = [liveRow({ status: { model: "claude-opus-4-8", branch: "main" } })];
    render(<NowRail />, { wrapper: wrap(SID) });
    expect(screen.getByTestId("now-sibling").querySelector(".kb-nowrail__sibtitle")?.getAttribute("dir")).toBe("auto");
    const status = screen.getByTestId("now-sec-status");
    const model = status.querySelector<HTMLElement>('[data-chip="model"]')!;
    const branch = status.querySelector<HTMLElement>('[data-chip="branch"]')!;
    expect(model.firstChild?.textContent).toBe("claude-opus-4-8");
    expect(model.title).toContain("Model");
    expect(model.querySelector(".kb-nowrail__sr")?.textContent).toBe(`, ${model.title}`);
    expect(model.getAttribute("dir")).toBeNull();
    expect(branch.firstChild?.textContent).toBe("main");
    expect(branch.getAttribute("dir")).toBe("auto");
    expect(branch.querySelector(".kb-nowrail__sr")?.textContent).toContain("Git branch");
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
    expect(container.querySelector('[data-testid="now-rail"]')?.lastElementChild).toBe(seam);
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
  /** The rail with a query client, which the agents poll needs; every other hook is mocked above. */
  const mount = (presumed = false) => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, ...(presumed ? { presumed } : {}) }}>
            <NowRail />
          </TermRailContext.Provider>
        </MemoryRouter>
      </QueryClientProvider>,
    );
  };
  const settle = () => act(async () => void (await new Promise((r) => setTimeout(r, 30))));
  const list = (name: string) => ({ ...wire(name), session_id: SID });
  afterEach(() => vi.unstubAllGlobals());

  it("the line takes the place of the agents' number and opens the list", async () => {
    live.rows = [liveRow({ background: { agent: 5, shell: 1, other: 0 } })];
    stubAgents({ list: list("workflow-open") });
    mount();
    const line = await screen.findByTestId("agents-line");
    expect(screen.getByTestId("now-sec-activity").contains(line)).toBe(true);
    expect(screen.getByTestId("now-background").textContent).toBe("Background: 1 shell");
    fireEvent.click(line);
    expect(within(await screen.findByTestId("agents-list")).getAllByTestId("agent-row")).toHaveLength(6);
  });

  it("a captured subagent that the list has is not counted a second time", async () => {
    const kid = (name: string) => ({
      session_id: `kid-${name}`, display_name: name, started_at: 1, ended_at: 2, harness: "claude", files_edited_count: 0, tool_calls: 1, error_count: 0,
    });
    cardMock.card = fullCard({ children: { available: true, total: 2, items: [kid("a0000000000000004"), kid("scout")] } });
    stubAgents({ list: list("workflow-open") });
    mount();
    await screen.findByTestId("agents-line");
    expect(screen.getByTestId("now-subagents").textContent).toBe("Subagents: 1");
  });

  it("a daemon without the route: the number stays as it was", async () => {
    live.rows = [liveRow({ background: { agent: 2, shell: 0, other: 0 } })];
    const d = stubAgents({ list: null });
    mount();
    await settle();
    expect(d.asked).toHaveLength(1);
    expect(screen.queryByTestId("agents")).toBeNull();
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
  it("is 1 only while the bound session is blocked", () => {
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
    live.rows = [liveRow({ blocked: true })];
    const guess = ({ children }: { children: ReactNode }) => (
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid: SID, presumed: true }}>{children}</TermRailContext.Provider>
      </MemoryRouter>
    );
    expect(renderHook(() => useNowBadge(), { wrapper: guess }).result.current).toBeUndefined();
  });
});
