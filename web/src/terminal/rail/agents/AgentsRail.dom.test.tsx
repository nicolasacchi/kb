// @vitest-environment jsdom
// AGENTVIEW - the Agents tab: the list in the order of the work, what a poll may move and what not, one agent in the
// place of the list, and what is there when the tab comes back. The daemon is a fetch stub that serves the routes' own
// answers.

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement, ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const env = vi.hoisted(() => ({ phone: false }));
vi.mock("../../../hooks/useIsMobile", async (orig) => ({ ...(await orig<typeof IsMobile>()), usePhonePanel: () => env.phone }));
// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import type * as ArtifactHost from "../../../hooks/useArtifactHost";
import type * as IsMobile from "../../../hooks/useIsMobile";
import { termAgentsKey } from "../../../hooks/useTermAgents";
import { aboutAtWork, aboutFinished } from "../../agents/about.testkit";
import { AGENTS_OLD_RUNNER } from "../../agents/AgentsLine";
import { FIXTURE_SID as SID, isAbout, isTail, stubAgents, wire, type FakeAgentsDaemon } from "../../agents/agentsFixture.testutil";
import { resetAgentsTab, showRunInTab } from "../../agents/agentsTab";
import { TermRailContext, type TermRailContextValue } from "../context";
import { AGENTS_NOT_LINKED, AGENTS_NOT_READ, AGENTS_PRESUMED, AgentsRail } from "./AgentsRail";
import { useAgentsBadge } from "./useAgentsBadge";

const TERM = "t1";
type Wire = Record<string, unknown>;
type Opts = Partial<TermRailContextValue> & { qc?: QueryClient };

const client = (): QueryClient => new QueryClient({ defaultOptions: { queries: { retry: false } } });
function around({ qc = client(), ...ctx }: Opts) {
  return ({ children }: { children: ReactNode }): ReactElement => (
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: TERM, harness: "claude", sid: SID, ...ctx }}>{children}</TermRailContext.Provider>
      </MemoryRouter>
    </QueryClientProvider>
  );
}
function mount(o: Opts = {}) {
  const qc = o.qc ?? client();
  const r = render(<AgentsRail />, { wrapper: around({ ...o, qc }) });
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
const settle = (): Promise<void> =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
const list = (): Promise<HTMLElement> => screen.findByTestId("agents-list");
const nameOf = (row: Element): string => row.querySelector(".kb-agents__label")?.textContent ?? "";
const shown = (root: HTMLElement = screen.getByTestId("agents-list")): string[] => within(root).queryAllByTestId("agent-row").map(nameOf);
const rowOf = (label: string): HTMLElement => {
  const hit = screen.getAllByTestId("agent-row").find((r) => nameOf(r) === label);
  if (!hit) throw new Error(`no row ${label}`);
  return hit;
};
const press = (label: string): void => void fireEvent.click(within(rowOf(label)).getByTestId("agent-open"));
const doing = (label: string): string => within(rowOf(label)).getByTestId("agent-doing").textContent ?? "";
const agentsOf = (w: Wire): Wire[] => (w.runs as { agents: Wire[] }[])[0].agents;
const change = (w: Wire, label: string, over: Wire): Wire => {
  Object.assign(agentsOf(w).find((a) => a.label === label)!, over);
  return w;
};

const ALL = ["facts-omp", "judge-security", "judge-ui", "judge-wire", "judge-docs", "explorer"];

afterEach(() => {
  cleanup();
  resetAgentsTab();
  env.phone = false;
  vi.unstubAllGlobals();
});

describe("the list", () => {
  it("the workflow phase by phase, in the order of the phases; then what the session started itself; older ones closed", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    await list();
    expect(shown()).toEqual(ALL);
    expect(screen.getAllByTestId("agents-phase").map((p) => p.textContent)).toEqual(["1 Study \u00b7 1 failed", "2 Check \u00b7 4 running"]);
    expect(screen.getByTestId("agents-run-state").textContent).toBe("running, 14 min");
    expect(screen.getByTestId("agents-direct").textContent).toContain("Started directly");
    expect(screen.getByTestId("agents-earlier").textContent).toBe("1 earlier workflow");
    expect(screen.getByTestId("agents-earlier").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(screen.getByTestId("agents-finished"));
    expect(shown().slice(0, 3)).toEqual(["facts-omp", "facts-claude", "facts-runner"]);
  });

  it("a row says who, for how long and what it does, and no other figure", async () => {
    stubAgents({ list: change(wire("workflow-open"), "facts-omp", { said: undefined }) });
    mount();
    await list();
    expect(rowOf("judge-security").textContent).toBe("judge-security10 minRunning: git grep -n bound_tail");
    expect(doing("judge-ui")).toBe("Last: read ConvView.tsx\u00b7 no news for 2 min");
    expect(within(rowOf("judge-ui")).getByTestId("agent-doing").hasAttribute("data-warn")).toBe(false);
    expect(rowOf("judge-docs").textContent).toContain("second try");
    expect(doing("facts-omp")).toBe("Stopped on a usage limit");
  });

  it("a finished or failed one shows its own first sentence when the daemon sends it, and a failed workflow its reason", async () => {
    const w = wire("workflow-completed");
    Object.assign((w.runs as Wire[])[0], { status: "failed", said: "The script threw an error." });
    change(w, "facts-omp", { said: "You have hit your weekly limit." });
    change(w, "facts-claude", { said: "Two files declare the route." });
    stubAgents({ list: w });
    mount();
    await list();
    expect(screen.getByTestId("agents-run-said").textContent).toBe("The script threw an error.");
    expect(doing("facts-omp")).toBe("Stopped on a usage limit: You have hit your weekly limit.");
    fireEvent.click(screen.getAllByTestId("agents-finished")[0]);
    expect(doing("facts-claude")).toBe("Two files declare the route.");
  });

  it("no news is a warning only after ten minutes, and never while a command runs", async () => {
    const w = change(wire("workflow-open"), "judge-ui", { last_write_unix: 1_800_000_000 - 660 });
    change(w, "judge-security", { last_write_unix: 1_800_000_000 - 1200, pending: { count: 1, name: "Bash", target: "just ci", since_unix: 1_800_000_000 - 1200 } });
    stubAgents({ list: w });
    mount();
    await list();
    expect(within(rowOf("judge-ui")).getByTestId("agent-doing").hasAttribute("data-warn")).toBe(true);
    expect(doing("judge-security")).toBe("Running: just cifor 20 min");
    expect(within(rowOf("judge-security")).getByTestId("agent-doing").hasAttribute("data-warn")).toBe(false);
  });

  it("a phase in which all have finished is one line, but it does not close while somebody looks at it", async () => {
    const d = stubAgents({ list: wire("workflow-completed") });
    mount();
    await list();
    expect(screen.getAllByTestId("agents-phase").map((p) => [p.tagName, p.textContent])).toEqual([
      ["P", "1 Study \u00b7 2 failed"],
      ["BUTTON", "2 Check \u00b7 2 finished"],
    ]);
    cleanup();
    resetAgentsTab();
    d.list = change(wire("workflow-open"), "facts-omp", { state: "open" });
    const two = mount();
    await list();
    expect(shown()).toContain("facts-omp");
    await two.poll(d, change(wire("workflow-open"), "facts-omp", { state: "finished", said: undefined, ended_unix: 1_800_000_000 }));
    // Its last agent finished: the row is still there, and says it.
    expect(doing("facts-omp")).toBe("Finished");
    expect(screen.getAllByTestId("agents-phase")[0].textContent).toBe("1 Study \u00b7 3 finished");
    cleanup();
    mount();
    await list();
    expect(shown()).not.toContain("facts-omp");
  });

  it("a poll moves no row; one that ends goes under the line of the finished ones", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    const { poll } = mount();
    await list();
    fireEvent.click(screen.getByTestId("agents-earlier"));
    const next = wire("workflow-open");
    agentsOf(next).reverse();
    await poll(d, next);
    expect(shown()).toEqual(ALL);
    // What was opened out stays so.
    expect(screen.getByTestId("agents-earlier").getAttribute("aria-expanded")).toBe("true");
    await poll(d, change(next, "judge-ui", { state: "finished", ended_unix: 1_800_000_000 }));
    expect(shown()).toEqual(ALL.filter((x) => x !== "judge-ui"));
    // Tried again it has another id, and the place it had.
    await poll(d, change(next, "judge-security", { id: "a00000000000000aa", tries: 2, earlier_ids: ["a0000000000000001"] }));
    expect(shown()[1]).toBe("judge-security");
  });

  it("a newer workflow does not close the one that stands open", async () => {
    const before = wire("workflow-completed");
    const d = stubAgents({ list: before, run: before });
    const { poll } = mount();
    await list();
    const next = wire("workflow-open");
    const runs = next.runs as Wire[];
    Object.assign(runs[0], { id: "wf_00000009-eee", name: "next-wave" });
    next.runs = [runs[0], { ...(before.runs as Wire[])[0], agents_omitted: true, agents: [] }];
    await poll(d, next);
    await waitFor(() => expect(screen.getAllByTestId("agents-run").map((r) => r.dataset.run)).toEqual(["wf_00000009-eee", "wf_00000001-aaa"]));
  });

  it("asks for the agents of an older workflow only when it is opened", async () => {
    const older = wire("workflow-open");
    const runs = older.runs as Wire[];
    runs[1] = { ...runs[1], agents_omitted: false, agents: [{ id: "b1", label: "old-one", state: "finished", tries: 1, earlier_ids: [], readable: true }] };
    const d = stubAgents({ list: wire("workflow-open"), run: older });
    mount();
    await list();
    fireEvent.click(screen.getByTestId("agents-earlier"));
    const line = screen.getByTestId("agents-earlier-run");
    expect(line.textContent).toBe("first-study \u00b7 completed \u00b7 11 finished");
    expect(d.asked.some((u) => u.includes("run="))).toBe(false);
    fireEvent.click(line);
    await waitFor(() => expect(screen.getAllByTestId("agents-finished")).toHaveLength(2));
    expect(d.asked.filter((u) => u.endsWith("?run=wf_00000002-bbb"))).toHaveLength(1);
  });

  it("the agents of an omp session: the same rows, and no heading over the only group", async () => {
    stubAgents({ list: wire("omp") });
    mount({ harness: "omp" });
    await list();
    expect(screen.queryByTestId("agents-run")).toBeNull();
    expect(screen.getByTestId("agents-direct").textContent).not.toContain("Started directly");
    expect(doing("Explorer")).toBe("Running: git status");
  });

  it("an agent's own words are text, never markup", async () => {
    const w = wire("direct");
    Object.assign((w.direct as Wire[])[0], { label: "<img src=x onerror=alert(1)>" });
    stubAgents({ list: w });
    mount();
    await list();
    expect(shown()[0]).toBe("<img src=x onerror=alert(1)>");
    expect(screen.getByTestId("agents-tab").querySelector("img")).toBeNull();
  });

  it("an agent without a file to read is a row and no button", async () => {
    const w = wire("direct");
    Object.assign((w.direct as Wire[])[0], { readable: false });
    stubAgents({ list: w });
    mount();
    await list();
    expect(within(rowOf("Map the routes")).queryByTestId("agent-open")).toBeNull();
  });

  it("says that the list is cut, that there is none, and that it is an older one", async () => {
    stubAgents({ list: wire("capped") });
    mount();
    expect((await screen.findByTestId("agents-more")).textContent).toContain("37 older files are left out");
    cleanup();
    stubAgents({ list: wire("none") });
    mount();
    expect((await list()).textContent).toBe("No agents so far.");
    cleanup();
    const d = stubAgents({ list: wire("workflow-open") });
    const { poll } = mount();
    await list();
    await poll(d, { ...wire("runner-too-old"), reason: "unavailable" });
    expect(screen.getByTestId("agents-stale").textContent).toMatch(/^The agents cannot be read now\. Last read \d+ s ago\.$/);
    expect(shown()).toEqual(ALL);
  });
});

describe("no list: one sentence that says why", () => {
  const why = async (): Promise<string> => (await screen.findByTestId("agents-why")).textContent ?? "";
  it("no session, a guessed one, an old runner, a daemon without the route", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount({ sid: undefined });
    expect(await why()).toBe(AGENTS_NOT_LINKED);
    cleanup();
    mount({ presumed: true });
    expect(await why()).toBe(AGENTS_PRESUMED);
    await settle();
    expect(d.asked.filter((u) => u.includes("/agents"))).toEqual([]);
    cleanup();
    stubAgents({ list: wire("runner-too-old") });
    mount();
    expect(await why()).toBe(AGENTS_OLD_RUNNER);
    cleanup();
    stubAgents({ list: null });
    mount();
    expect(await why()).toBe(AGENTS_NOT_READ);
  });

  it("has the agents of the last save then, and not beside a list", async () => {
    const other = {
      [`/api/sessions/${SID}/card`]: { kb: "demo", children: { items: [{ session_id: "s-child", display_name: "scout", tool_calls: 3, error_count: 0 }] } },
    };
    stubAgents({ list: null, other });
    mount();
    const saved = await screen.findByTestId("agents-last-save");
    expect(saved.textContent).toContain("From the last save");
    fireEvent.click(within(saved).getByTestId("convview-subagents-head"));
    expect(within(saved).getByTestId("convview-subagent-name").textContent).toBe("scout");
    cleanup();
    stubAgents({ list: wire("workflow-open"), other });
    mount();
    await list();
    await settle();
    expect(screen.queryByTestId("agents-last-save")).toBeNull();
  });
});

describe("one agent in the place of the list", () => {
  it.each(["claude", "omp"])("opens its page without its turns; Back finds the list as it was, with the keyboard on the row (%s)", async (harness) => {
    const d = stubAgents({ list: wire("workflow-open"), about: aboutFinished() });
    mount({ harness });
    await list();
    fireEvent.click(screen.getByTestId("agents-finished"));
    press("facts-claude");
    const page = await screen.findByTestId("agent-glance");
    expect(screen.queryByTestId("agents-list")).toBeNull();
    expect(within(page).getByTestId("agent-name").textContent).toBe("facts-claude");
    expect(document.activeElement).toBe(screen.getByTestId("agents-back"));
    await screen.findByTestId("agent-gave");
    expect(d.asked.filter(isAbout)).toEqual([`/api/terms/${TERM}/agents/a0000000000000007/about?run=wf_00000001-aaa`]);
    expect(d.asked.filter(isTail)).toEqual([]);
    // For reading only.
    expect(page.querySelector("textarea, input")).toBeNull();
    fireEvent.click(screen.getByTestId("agents-back"));
    expect(screen.getByTestId("agents-finished").getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(within(rowOf("facts-claude")).getByTestId("agent-open"));
  });

  it("Esc closes the agent and goes no further; with the list there it is not taken", async () => {
    stubAgents({ list: wire("workflow-open"), about: aboutAtWork() });
    mount();
    await list();
    press("explorer");
    const above = vi.fn();
    document.body.addEventListener("keydown", above);
    fireEvent.keyDown(await screen.findByTestId("agents-back"), { key: "Escape" });
    expect(above).not.toHaveBeenCalled();
    expect(screen.queryByTestId("agent-glance")).toBeNull();
    fireEvent.keyDown(within(rowOf("explorer")).getByTestId("agent-open"), { key: "Escape" });
    expect(above).toHaveBeenCalledTimes(1);
    document.body.removeEventListener("keydown", above);
  });

  it("is still open when the tab comes back, with what was opened out in it; another session has nothing of it", async () => {
    stubAgents({ list: wire("workflow-open"), about: aboutFinished() });
    const qc = client();
    const one = mount({ qc });
    await list();
    press("judge-security");
    fireEvent.click(await screen.findByTestId("agent-fold-request"));
    one.unmount();
    const two = mount({ qc });
    expect(screen.getByTestId("agent-name").textContent).toBe("judge-security");
    expect(screen.getByTestId("agent-fold-request").getAttribute("aria-expanded")).toBe("true");
    two.unmount();
    stubAgents({ list: { ...wire("workflow-open"), session_id: "another" } });
    mount({ qc, sid: "another" });
    await list();
    expect(screen.queryByTestId("agent-glance")).toBeNull();
    expect(shown()).toEqual(ALL);
  });

  it("stays open when it ends, and says so", async () => {
    const d = stubAgents({ list: wire("workflow-open"), about: aboutAtWork() });
    const { poll } = mount();
    await list();
    press("judge-ui");
    expect((await screen.findByTestId("agent-state")).textContent).toBe("Running for 9 min");
    await poll(d, change(wire("workflow-open"), "judge-ui", { state: "finished", ended_unix: 1_800_000_000 }));
    expect(screen.getByTestId("agent-state").textContent).toBe("Finished, took 9 min");
  });

  it("an agent that left the list says so in one line", async () => {
    const d = stubAgents({ list: wire("workflow-open"), about: aboutAtWork() });
    const { poll } = mount();
    await list();
    press("explorer");
    await screen.findByTestId("agent-glance");
    await poll(d, { ...wire("workflow-open"), direct: [] });
    expect(screen.getByTestId("agent-says").textContent).toContain("not in the list");
    expect(screen.getByTestId("agents-back")).toBeTruthy();
  });
});

describe("a workflow that the page asked for", () => {
  it("is opened out and comes into view, and an open agent goes back to the list", async () => {
    const older = wire("workflow-open");
    const runs = older.runs as Wire[];
    runs[1] = { ...runs[1], agents_omitted: false, agents: [{ id: "b1", label: "old-one", state: "failed", tries: 1, earlier_ids: [], readable: true }] };
    stubAgents({ list: wire("workflow-open"), run: older, about: aboutAtWork() });
    const seen: string[] = [];
    // jsdom has none.
    const proto = HTMLElement.prototype as { scrollIntoView?: unknown };
    proto.scrollIntoView = function (this: HTMLElement) {
      seen.push(this.dataset.run ?? "");
    };
    try {
      mount();
      await list();
      press("explorer");
      await screen.findByTestId("agent-glance");
      act(() => showRunInTab(TERM, SID, "wf_00000002-bbb"));
      await waitFor(() => expect(shown()).toContain("old-one"));
      expect(seen).toEqual(["wf_00000002-bbb"]);
    } finally {
      delete proto.scrollIntoView;
    }
  });
});

describe("the phone", () => {
  it("has the same list and the same page, with a way back", async () => {
    env.phone = true;
    stubAgents({ list: wire("workflow-open"), about: aboutFinished() });
    mount();
    await list();
    expect(screen.getByTestId("agents-tab").hasAttribute("data-phone")).toBe(true);
    press("judge-security");
    const page = await screen.findByTestId("agent-glance");
    expect(page.hasAttribute("data-phone")).toBe(true);
    fireEvent.click(screen.getByTestId("agents-back"));
    expect(shown()).toEqual(ALL);
  });
});

describe("the count on the tab", () => {
  const badge = (o: Opts = {}) => renderHook(() => useAgentsBadge(), { wrapper: around(o) });
  it("is the number of agents that run, and nothing when none does", async () => {
    stubAgents({ list: wire("workflow-open") });
    const one = badge();
    await waitFor(() => expect(one.result.current).toBe(5));
    cleanup();
    stubAgents({ list: wire("workflow-completed") });
    const two = badge();
    await settle();
    expect(two.result.current).toBeUndefined();
  });
  it("a guessed session is not asked about", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    const { result } = badge({ presumed: true });
    await settle();
    expect(result.current).toBeUndefined();
    expect(d.asked.filter((path) => path.includes("/agents"))).toEqual([]);
  });
});
