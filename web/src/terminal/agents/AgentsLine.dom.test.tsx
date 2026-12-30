// @vitest-environment jsdom
// AGENTSUI - the Agents line, its list and one agent's turns, on the desktop and in the phone's sheets. The daemon is
// a fetch stub that serves the route's own golden answers.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import type * as ArtifactHost from "../../hooks/useArtifactHost";
import { termAgentsKey } from "../../hooks/useTermAgents";
import type { SubagentCard } from "../convview/convSubagents";
import { AgentsFeed, CapturedSubagents } from "./AgentsFeed";
import { AGENTS_OLD_RUNNER } from "./AgentsLine";
// Loaded here, so a first press does not wait for the module.
import "./AgentTurns";
import { ConvAgentsLine } from "./ConvAgentsLine";
import { FIXTURE_SID as SID, isTail, stubAgents, wire, type FakeAgentsDaemon } from "./agentsFixture.testutil";

const TERM = "ws-1";

interface Opts {
  phone?: boolean;
  presumed?: boolean;
  background?: number;
  cards?: SubagentCard[];
}

function mount(o: Opts = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const cards = o.cards ?? [];
  const tree: ReactElement = (
    <QueryClientProvider client={qc}>
      <AgentsFeed termId={TERM} sid={SID} presumed={o.presumed ?? false} working background={o.background ?? 0}>
        <CapturedSubagents cards={cards} reader={null} sessionId={SID} />
        <ConvAgentsLine phone={o.phone ?? false} background={o.background ?? 0} cards={cards} reader={null} />
      </AgentsFeed>
    </QueryClientProvider>
  );
  const r = render(tree);
  /** The next poll's answer. */
  const poll = async (d: FakeAgentsDaemon, list: unknown): Promise<void> => {
    d.list = list;
    await act(async () => {
      await qc.refetchQueries({ queryKey: termAgentsKey(TERM, SID), exact: true });
      // The query client tells its readers on a timer of its own.
      await new Promise((done) => setTimeout(done, 20));
    });
  };
  return { ...r, qc, poll };
}

/** Lets every answer that is on its way arrive. */
const settle = (): Promise<void> =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
const openList = async (): Promise<void> => {
  fireEvent.click(await screen.findByTestId("agents-line"));
  await screen.findByTestId("agents-list");
};
const nameOf = (row: Element): string => row.querySelector(".kb-agents__name")?.textContent ?? "";
const shown = (root: HTMLElement = screen.getByTestId("agents-list")): string[] => within(root).queryAllByTestId("agent-row").map(nameOf);
const rowOf = (label: string): HTMLElement => {
  const hit = screen.getAllByTestId("agent-row").find((r) => nameOf(r) === label);
  if (!hit) throw new Error(`no row ${label}`);
  return hit;
};
const press = (label: string): void => {
  fireEvent.click(within(rowOf(label)).getByTestId("agent-open"));
};

/** The agents a session started itself, and one more that finished long ago. */
const withOld = (): Record<string, unknown> => {
  const list = wire("direct");
  (list.direct as unknown[]).push({
    id: "a0000000000000005", label: "Old one", tries: 1, earlier_ids: [], state: "finished", readable: true, started_unix: 1_799_990_000, ended_unix: 1_799_990_500,
  });
  return list;
};
/** Opens the two folds the old one is under, then its row. */
const openOld = (): void => {
  fireEvent.click(screen.getByTestId("agents-earlier-direct"));
  fireEvent.click(screen.getAllByTestId("agents-finished").at(-1)!);
  press("Old one");
};

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the line", () => {
  it("says how many run and how the others ended; the list is closed", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    const line = await screen.findByTestId("agents-line");
    expect(line.textContent).toBe("Agents5 running · 2 finished · 1 stopped on a limit");
    expect(line.getAttribute("aria-expanded")).toBe("false");
    expect(line.getAttribute("aria-label")).toBe("Agents: 5 running, 2 finished, 1 stopped on a limit");
    expect(screen.queryByTestId("agents-list")).toBeNull();
  });

  it("is shorter on the phone", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount({ phone: true });
    expect((await screen.findByTestId("agents-line")).textContent).toBe("Agents5 running · 2 done · 1 on a limit");
  });

  it("a daemon without the route shows nothing at all, even with background agents reported", async () => {
    const d = stubAgents({ list: null });
    const { container } = mount({ background: 3 });
    await settle();
    expect(d.asked).toEqual([`/api/terms/${TERM}/agents`]);
    expect(container.textContent).toBe("");
  });

  it("no agents, or agents that ended long ago: no line", async () => {
    stubAgents({ list: wire("none") });
    const one = mount();
    await settle();
    expect(one.container.textContent).toBe("");
    cleanup();
    stubAgents({ list: wire("workflow-completed") });
    const two = mount();
    await settle();
    expect(two.container.textContent).toBe("");
  });

  it("an old runner is worth a word only when the harness says that agents run", async () => {
    stubAgents({ list: wire("runner-too-old") });
    const none = mount();
    await settle();
    expect(none.container.textContent).toBe("");
    cleanup();
    mount({ background: 2 });
    expect((await screen.findByTestId("agents-old-runner")).textContent).toBe(AGENTS_OLD_RUNNER);
  });

  it("a guessed session is not asked about", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    const { container } = mount({ presumed: true });
    await settle();
    expect(d.asked).toEqual([]);
    expect(container.textContent).toBe("");
  });
});

describe("the list on the desktop", () => {
  it("has the phase that works first, folds the finished ones and names every state", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    await openList();
    expect(shown()).toEqual(["judge-security", "judge-ui", "judge-wire", "judge-docs", "facts-omp", "explorer"]);
    expect(rowOf("judge-ui").textContent).toContain("no news for 2 min");
    expect(rowOf("judge-docs").textContent).toContain("second try");
    expect(within(rowOf("facts-omp")).getByTestId("agent-doing").textContent).toBe("stopped on a usage limit");
    const fold = screen.getByTestId("agents-finished");
    expect(fold.textContent).toBe("2 finished");
    fireEvent.click(fold);
    expect(shown()).toContain("facts-claude");
  });

  it("a poll moves no row, and a row that ends goes under the fold", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    const { poll } = mount();
    await openList();
    const next = wire("workflow-open");
    const agents = (next.runs as { agents: Record<string, unknown>[] }[])[0].agents;
    agents.reverse();
    await poll(d, next);
    expect(shown()).toEqual(["judge-security", "judge-ui", "judge-wire", "judge-docs", "facts-omp", "explorer"]);
    const ui = agents.find((a) => a.label === "judge-ui")!;
    Object.assign(ui, { state: "finished", ended_unix: 1_800_000_000 });
    await poll(d, next);
    expect(shown()).toEqual(["judge-security", "judge-wire", "judge-docs", "facts-omp", "explorer"]);
  });

  it("asks for an older run only when it is opened", async () => {
    const older = wire("workflow-open");
    const runs = older.runs as Record<string, unknown>[];
    runs[1] = { ...runs[1], agents_omitted: false, agents: [{ id: "b1", label: "old-one", state: "finished", tries: 1, earlier_ids: [], readable: true }] };
    const d = stubAgents({ list: wire("workflow-open"), run: older });
    mount();
    await openList();
    fireEvent.click(screen.getByTestId("agents-earlier"));
    const line = screen.getByTestId("agents-earlier-run");
    expect(line.textContent).toBe("first-study · completed · 11 finished");
    expect(d.asked.some((u) => u.includes("run="))).toBe(false);
    fireEvent.click(line);
    await waitFor(() => expect(screen.getAllByTestId("agents-finished")).toHaveLength(2));
    expect(d.asked.filter((u) => u.endsWith("?run=wf_00000002-bbb"))).toHaveLength(1);
  });

  it("opens the turns of one agent under its row, one at a time", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount();
    await openList();
    press("judge-security");
    await waitFor(() => expect(within(rowOf("judge-security")).getByTestId("agent-turns").textContent).toContain("Find who calls bound_tail."));
    expect(d.asked.filter(isTail)).toEqual([`/api/terms/${TERM}/agents/a0000000000000001/tail?run=wf_00000001-aaa`]);
    press("explorer");
    await waitFor(() => expect(within(rowOf("explorer")).queryByTestId("agent-turns")).not.toBeNull());
    expect(screen.getAllByTestId("agent-turns")).toHaveLength(1);
    // The session started this one itself: it has no run.
    await waitFor(() => expect(d.asked.filter(isTail).at(-1)).toBe(`/api/terms/${TERM}/agents/a0000000000000009/tail`));
    press("explorer");
    expect(screen.queryByTestId("agent-turns")).toBeNull();
  });

  it("the open turns stay where they are when the agent ends", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    const { poll } = mount();
    await openList();
    press("judge-ui");
    await waitFor(() => expect(screen.queryByTestId("agent-turns")).not.toBeNull());
    const next = wire("workflow-open");
    Object.assign((next.runs as { agents: Record<string, unknown>[] }[])[0].agents[1], { state: "finished", ended_unix: 1_800_000_000 });
    await poll(d, next);
    expect(shown()[1]).toBe("judge-ui");
    expect(screen.getByTestId("agent-turns").getAttribute("data-state")).toBe("finished");
  });

  it("a finished older agent opens where it is, and stays there", async () => {
    const d = stubAgents({ list: withOld() });
    const { poll } = mount();
    await openList();
    openOld();
    const turns = await screen.findByTestId("agent-turns");
    expect(rowOf("Old one").contains(turns)).toBe(true);
    expect(screen.getByTestId("agents-direct").contains(turns)).toBe(false);
    await poll(d, withOld());
    expect(screen.getByTestId("agent-turns")).toBe(turns);
  });

  it("an agent of the newest run opens where it is when that run ended long ago", async () => {
    const list = wire("workflow-completed");
    list.open = 1;
    list.direct = (wire("direct").direct as unknown[]).slice(0, 1);
    stubAgents({ list });
    mount();
    await openList();
    expect(shown()).toEqual(["Map the routes"]);
    fireEvent.click(screen.getByTestId("agents-earlier"));
    fireEvent.click(screen.getAllByTestId("agents-earlier-run")[0]);
    fireEvent.click(screen.getAllByTestId("agents-finished")[0]);
    press("judge-security");
    const turns = await screen.findByTestId("agent-turns");
    expect(rowOf("judge-security").contains(turns)).toBe(true);
    expect(screen.queryByTestId("agents-run")).toBeNull();
  });

  it("the open turns stay when a newer run begins", async () => {
    const before = wire("workflow-completed");
    const ended = (before.runs as Record<string, unknown>[])[0];
    ended.ended_unix = 1_799_999_900;
    const d = stubAgents({ list: before, run: before });
    const { poll } = mount();
    await openList();
    press("facts-omp");
    const turns = await screen.findByTestId("agent-turns");
    const next = wire("workflow-open");
    next.runs = [(next.runs as unknown[])[0], { ...ended, agents_omitted: true, agents: [] }];
    Object.assign((next.runs as Record<string, unknown>[])[0], { id: "wf_00000009-eee", name: "next-wave" });
    await poll(d, next);
    expect(screen.getAllByTestId("agents-run")).toHaveLength(2);
    expect(screen.getByTestId("agent-turns")).toBe(turns);
    expect(d.asked.filter((u) => u.endsWith("?run=wf_00000001-aaa") && !isTail(u))).toHaveLength(1);
  });

  it("says why there are no turns, and Retry reads them again", async () => {
    const d = stubAgents({ list: wire("workflow-open"), tail: wire("tail-unavailable") });
    mount();
    await openList();
    press("judge-security");
    await waitFor(() => expect(screen.getByTestId("agent-turns").textContent).toContain("Could not load this agent's turns."));
    d.tail = wire("tail");
    fireEvent.click(screen.getByTestId("agent-turns-retry"));
    await waitFor(() => expect(screen.getByTestId("agent-turns").textContent).not.toContain("Could not load"));
    expect(screen.queryByTestId("agent-turns-retry")).toBeNull();
    expect(d.asked.filter(isTail).length).toBeGreaterThan(1);
  });

  it("offers no Retry for turns that were not found", async () => {
    stubAgents({ list: wire("workflow-open"), tail: { ...wire("tail-unavailable"), reason: "not-found" } });
    mount();
    await openList();
    press("judge-security");
    await waitFor(() => expect(screen.getByTestId("agent-turns").textContent).toBe("This agent's turns were not found."));
    expect(screen.queryByTestId("agent-turns-retry")).toBeNull();
  });

  it("an agent without a file to read is a row and no button", async () => {
    const list = wire("direct");
    Object.assign((list.direct as Record<string, unknown>[])[0], { readable: false });
    stubAgents({ list });
    mount();
    await openList();
    expect(within(rowOf("Map the routes")).queryByTestId("agent-open")).toBeNull();
  });

  it("an agent's own words are text, never markup", async () => {
    const list = wire("direct");
    Object.assign((list.direct as Record<string, unknown>[])[0], { label: "<img src=x onerror=alert(1)>" });
    stubAgents({ list });
    mount();
    await openList();
    expect(shown()[0]).toBe("<img src=x onerror=alert(1)>");
    expect(screen.getByTestId("agents").querySelector("img")).toBeNull();
  });

  it("says that the list is cut", async () => {
    stubAgents({ list: wire("capped") });
    mount();
    await openList();
    expect(screen.getByTestId("agents-more").textContent).toContain("37 older files are left out");
  });

  it("Esc in the list folds it and goes no further", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    await openList();
    const above = vi.fn();
    document.body.addEventListener("keydown", above);
    fireEvent.keyDown(screen.getByTestId("agents-line"), { key: "Escape" });
    document.body.removeEventListener("keydown", above);
    expect(above).not.toHaveBeenCalled();
    expect(screen.queryByTestId("agents-list")).toBeNull();
    expect(screen.queryByTestId("agents-line")).not.toBeNull();
  });
});

describe("the phone", () => {
  it("opens the list as a sheet, an agent over it, and goes back one step at a time", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount({ phone: true });
    await openList();
    const sheet = screen.getByTestId("agents-sheet");
    expect(sheet.closest('[role="dialog"]')).not.toBeNull();
    fireEvent.click(within(sheet).getByTestId("agents-finished"));
    press("judge-security");
    const page = await screen.findByTestId("agent-page");
    expect(within(page).getByTestId("agent-page-facts").textContent).toBe("opus · Bash · git grep -n bound_tail · 40 s");
    await waitFor(() => expect(within(page).getByTestId("agent-turns").textContent).toContain("Find who calls bound_tail."));
    // The turns are on the page only, and nothing on it writes to the agent.
    expect(within(sheet).queryByTestId("agent-turns")).toBeNull();
    expect(page.querySelector("textarea, input")).toBeNull();

    fireEvent.click(within(page).getByTestId("agent-back"));
    expect(screen.queryByTestId("agent-page")).toBeNull();
    // The list is the one that was left: the fold is still open.
    expect(within(sheet).getByTestId("agents-finished").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(within(sheet).getByTestId("agents-close"));
    expect(screen.queryByTestId("agents-sheet")).toBeNull();
  });
});

describe("an older agent on the phone", () => {
  it("opens as a page, and Back finds the list as it was", async () => {
    stubAgents({ list: withOld() });
    mount({ phone: true });
    await openList();
    openOld();
    fireEvent.click(within(await screen.findByTestId("agent-page")).getByTestId("agent-back"));
    expect(screen.queryByTestId("agent-page")).toBeNull();
    expect(shown(screen.getByTestId("agents-sheet"))).toContain("Old one");
  });
});

describe("a captured subagent that is one of the agents", () => {
  const card = (name: string): SubagentCard => ({
    key: `s:${name}`,
    name,
    toolCalls: 1,
    errors: 0,
    tokens: null,
    files: null,
    open: { kind: "session", sessionId: `child-${name}` },
  });

  it("has one row, with the link to its transcript", async () => {
    stubAgents({ list: wire("workflow-open") });
    // The first try of judge-docs, and one the list does not have.
    mount({ cards: [card("a0000000000000004"), card("scout")] });
    await openList();
    fireEvent.click(screen.getByTestId("convview-subagents-head"));
    expect(screen.getAllByTestId("convview-subagent-name").map((n) => n.textContent)).toEqual(["scout"]);
    press("judge-docs");
    expect(within(rowOf("judge-docs")).getByTestId("agent-transcript").getAttribute("href")).toContain("child-a0000000000000004");
  });

  it("stays in the strip while there is no list", async () => {
    stubAgents({ list: null });
    mount({ cards: [card("a0000000000000004")] });
    await settle();
    fireEvent.click(screen.getByTestId("convview-subagents-head"));
    expect(screen.getAllByTestId("convview-subagent-name")).toHaveLength(1);
  });
});
