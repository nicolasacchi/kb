// @vitest-environment jsdom
// AGENTSUI - a workflow's own line in the conversation: how it ended, and a button that shows its agents in the Agents
// tab. Drawn by the real turn list; the daemon is a fetch stub that serves the route's golden answers.

import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../../api/generated/Item";
import { ConvViewList } from "../convview/ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "../convview/convKinds";
import { EMPTY_CTX } from "../convview/convLinks";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { TermRailContext } from "../rail/context";
import { AgentsFeed } from "./AgentsFeed";
import { FIXTURE_SID as SID, stubAgents, wire } from "./agentsFixture.testutil";
import { resetAgentsTab, runFold, useAgentsTab } from "./agentsTab";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const openTab = vi.fn();
function mount(taskId: string | null, tabs = true) {
  const card = { item: "WorkflowCard", name: "review-wave", description: "Look twice", phases: [], task_id: taskId } as Item;
  const turns = [mkTurn(0, { items: [{ item: "Prose", text: "review it" }] }), mkTurn(1, { role: "assistant", items: [card] })];
  const g = groupTurns(turns);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "ws-1", harness: "claude", sid: SID, ...(tabs ? { openTab } : {}) }}>
        <AgentsFeed termId="ws-1" sid={SID} presumed={false} working={false} background={0}>
          <ConvViewList
            blocks={g.blocks}
            hiddenSubagent={0}
            visibleCount={turns.length}
            total={turns.length}
            canLoadOlder={false}
            loadingOlder={false}
            onLoadOlder={() => undefined}
            states={DEFAULT_KIND_STATES}
            linkCtx={EMPTY_CTX}
            presumed={false}
            place={null}
            onPlace={() => undefined}
            onAtEnd={() => undefined}
            foldWork={false}
          />
        </AgentsFeed>
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}

const settle = (): Promise<void> =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
afterEach(() => {
  cleanup();
  openTab.mockClear();
  resetAgentsTab();
  vi.unstubAllGlobals();
});

describe("a finished workflow in the conversation", () => {
  it("its folded line says how it ended", async () => {
    stubAgents({ list: wire("workflow-completed") });
    mount("w00000001");
    const end = await screen.findByTestId("workflow-end");
    expect(end.textContent).toBe("completed · 2 failed · 3 finished");
    expect(end.closest('[data-testid="convview-fold"]')).not.toBeNull();
  });

  it("opened out it says how long it took, and its button shows its agents in the tab; there is no table here", async () => {
    const d = stubAgents({ list: wire("workflow-open") });
    mount("w00000002");
    await screen.findByTestId("workflow-end");
    fireEvent.click(screen.getByTestId("convview-fold"));
    expect(screen.getByText("took 20 min")).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    const see = screen.getByTestId("workflow-see");
    expect(see.textContent).toBe("See its agents");
    // The terminal keeps the keyboard until the tab has it.
    expect(fireEvent.mouseDown(see)).toBe(false);
    fireEvent.click(see);
    expect(openTab.mock.calls).toEqual([["agents", see]]);
    // An older workflow is opened out there; the tab asks for its agents, not this line.
    const { result } = renderHook(() => useAgentsTab("ws-1", SID));
    expect(result.current.show?.run).toBe("wf_00000002-bbb");
    expect(result.current.folds.get(runFold("wf_00000002-bbb"))).toBe(true);
    expect(d.asked).toHaveLength(1);
  });

  it("where there is no tab to open it has its words and no button", async () => {
    stubAgents({ list: wire("workflow-completed") });
    mount("w00000001", false);
    await screen.findByTestId("workflow-end");
    fireEvent.click(screen.getByTestId("convview-fold"));
    expect(screen.getByText("took 16 min")).toBeTruthy();
    expect(screen.queryByTestId("workflow-see")).toBeNull();
  });

  it("without the route, or without a task id, the line is as it always was", async () => {
    stubAgents({ list: null });
    mount("w00000001");
    await settle();
    expect(screen.queryByTestId("workflow-end")).toBeNull();
    fireEvent.click(screen.getByTestId("convview-fold"));
    expect(screen.queryByTestId("workflow-see")).toBeNull();
    cleanup();
    stubAgents({ list: wire("workflow-completed") });
    mount(null);
    await settle();
    expect(screen.queryByTestId("workflow-end")).toBeNull();
  });
});
