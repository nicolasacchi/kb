// @vitest-environment jsdom
// AGENTSUI, AGENTVIEW - the one line about the agents on the page outside their tab: what it says, when it is there,
// and that a press opens the tab. The daemon is a fetch stub that serves the route's own golden answers.

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { TermRailContext } from "../rail/context";
import { AgentsFeed } from "./AgentsFeed";
import { AGENTS_OLD_RUNNER } from "./AgentsLine";
import { ConvAgentsLine } from "./ConvAgentsLine";
import { FIXTURE_SID as SID, stubAgents, wire } from "./agentsFixture.testutil";

const TERM = "ws-1";
const openTab = vi.fn();

interface Opts {
  phone?: boolean;
  presumed?: boolean;
  background?: number;
  /** Outside a terminal page there is no tab to open. */
  outside?: boolean;
}

function mount(o: Opts = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const line = (
    <AgentsFeed termId={TERM} sid={SID} presumed={o.presumed ?? false} working background={o.background ?? 0}>
      <ConvAgentsLine phone={o.phone ?? false} background={o.background ?? 0} />
    </AgentsFeed>
  );
  return render(
    <QueryClientProvider client={qc}>
      {o.outside === true ? line : <TermRailContext.Provider value={{ termId: TERM, harness: "claude", sid: SID, openTab }}>{line}</TermRailContext.Provider>}
    </QueryClientProvider>,
  );
}

/** Lets every answer that is on its way arrive. */
const settle = (): Promise<void> =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });

afterEach(() => {
  cleanup();
  openTab.mockClear();
  vi.unstubAllGlobals();
});

describe("the line", () => {
  it.each([false, true])("says how many run and how the others ended, and opens the Agents tab (phone: %s)", async (phone) => {
    stubAgents({ list: wire("workflow-open") });
    mount({ phone });
    const line = await screen.findByTestId("agents-line");
    expect(line.textContent).toBe("Agents: 5 running \u00b7 1 failed \u00b7 2 finished");
    expect(line.tagName).toBe("BUTTON");
    // It opens another place, not a list under itself.
    expect(line.hasAttribute("aria-expanded")).toBe(false);
    fireEvent.click(line);
    expect(openTab.mock.calls).toEqual([["agents", line]]);
    expect(screen.queryByTestId("agents-list")).toBeNull();
    expect(screen.queryByTestId("agents-sheet")).toBeNull();
  });

  it("the agents of omp are said in the same way", async () => {
    stubAgents({ list: wire("omp") });
    mount();
    expect((await screen.findByTestId("agents-line")).textContent).toMatch(/^Agents: \d+ running/);
  });

  it("a press in the conversation leaves the keyboard with the terminal", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount();
    expect(fireEvent.mouseDown(await screen.findByTestId("agents-line"))).toBe(false);
  });

  it("is plain text where there is no tab to open", async () => {
    stubAgents({ list: wire("workflow-open") });
    mount({ outside: true });
    expect((await screen.findByTestId("agents-line")).tagName).toBe("P");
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
