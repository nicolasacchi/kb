// @vitest-environment jsdom
// AGENTSUI - a workflow's own line in the conversation: how it ended, and on a press its agents as a table, failures
// first. Drawn by the real turn list; the daemon is a fetch stub that serves the route's golden answers.

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../../api/generated/Item";
import { ConvViewList } from "../convview/ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "../convview/convKinds";
import { EMPTY_CTX } from "../convview/convLinks";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { AgentsFeed } from "./AgentsFeed";
import { FIXTURE_SID as SID, stubAgents, wire } from "./agentsFixture.testutil";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function mount(taskId: string | null) {
  const card = { item: "WorkflowCard", name: "review-wave", description: "Look twice", phases: [], task_id: taskId } as Item;
  const turns = [mkTurn(0, { items: [{ item: "Prose", text: "review it" }] }), mkTurn(1, { role: "assistant", items: [card] })];
  const g = groupTurns(turns);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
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
    </QueryClientProvider>,
  );
}

const settle = (): Promise<void> =>
  act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
const rows = (): string[][] =>
  screen.getAllByTestId("workflow-agent").map((r) => Array.from(r.children).map((c) => c.textContent ?? ""));

afterEach(() => {
  cleanup();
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

  it("opens as a table, failures first", async () => {
    stubAgents({ list: wire("workflow-completed") });
    mount("w00000001");
    await screen.findByTestId("workflow-end");
    fireEvent.click(screen.getByTestId("convview-fold"));
    const toggle = screen.getByTestId("workflow-toggle");
    expect(toggle.textContent).toBe("completed · 2 failed · 3 finished · took 16 min");
    expect(screen.queryByTestId("workflow-table")).toBeNull();
    fireEvent.click(toggle);
    expect(Array.from(screen.getByTestId("workflow-table").querySelectorAll("thead th")).map((h) => h.textContent)).toEqual([
      "Agent",
      "Phase",
      "State",
      "Model",
      "Context",
      "Time",
    ]);
    expect(rows()).toEqual([
      ["facts-omp", "Study", "stopped on a usage limit", "sonnet", "141k", "9 min"],
      ["facts-old-form", "Study", "stopped on an error", "sonnet", "52k", "2 min"],
      ["facts-claude", "Study", "finished", "sonnet", "87k", "3 min"],
      ["judge-docs", "Check", "finished, second try", "sonnet", "120k", "11 min"],
      ["judge-security", "Check", "finished", "opus", "152k", "12 min"],
    ]);
    fireEvent.click(toggle);
    expect(screen.queryByTestId("workflow-table")).toBeNull();
  });

  it("asks for the agents of an older run when the table is opened", async () => {
    const run = wire("workflow-open");
    const runs = run.runs as Record<string, unknown>[];
    // Those that stopped on a limit are some of the others: they are not counted twice.
    Object.assign(runs[1].counts as Record<string, number>, { limit: 1 });
    runs[1] = { ...runs[1], agents_omitted: false, agents: [{ id: "b1", label: "old-one", state: "finished", tries: 1, earlier_ids: [], readable: true }] };
    const d = stubAgents({ list: wire("workflow-open"), run });
    mount("w00000002");
    await screen.findByTestId("workflow-end");
    fireEvent.click(screen.getByTestId("convview-fold"));
    expect(d.asked).toHaveLength(1);
    fireEvent.click(screen.getByTestId("workflow-toggle"));
    await waitFor(() => expect(rows()).toEqual([["old-one", "finished", "", "", ""]]));
    expect(d.asked[1]).toBe("/api/terms/ws-1/agents?run=wf_00000002-bbb");
    // The counts know more agents than the answer has: it is said, not hidden.
    expect(screen.getByText("10 more are not listed.")).toBeTruthy();
  });

  it("without the route, or without a task id, the line is as it always was", async () => {
    stubAgents({ list: null });
    mount("w00000001");
    await settle();
    expect(screen.queryByTestId("workflow-end")).toBeNull();
    fireEvent.click(screen.getByTestId("convview-fold"));
    expect(screen.queryByTestId("workflow-toggle")).toBeNull();
    cleanup();
    stubAgents({ list: wire("workflow-completed") });
    mount(null);
    await settle();
    expect(screen.queryByTestId("workflow-end")).toBeNull();
  });
});
