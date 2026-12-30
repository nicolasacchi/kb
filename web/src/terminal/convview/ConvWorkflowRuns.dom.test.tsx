// @vitest-environment jsdom
// The strip of a session's workflow agents: nothing without them, one folded line with the count,
// one row per run, and the run's agents only behind their toggle. Every name and id is invented.

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { WorkflowAgents } from "../../api/generated/WorkflowAgents";
import { ConvWorkflowRuns } from "./ConvWorkflowRuns";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const WORKFLOWS: WorkflowAgents = {
  since_unix: 1_767_225_600,
  waiting: 2,
  totals: { agents: 3, tokens: 61_000, tool_calls: 9, errors: 1 },
  runs: [
    {
      run_id: "wf_2",
      name: "two-steps",
      status: "completed",
      totals: { agents: 1, tokens: 60_000, tool_calls: 8, errors: 1 },
      agents: [
        { agent_id: "a1", label: "build it", phase: "Build", state: "retried", tokens: 20_000, tool_calls: 3, errors: 1 },
        { agent_id: "a2", label: "build it", phase: "Build", state: "finished", tokens: 40_000, tool_calls: 5, errors: 0 },
      ],
      not_listed: 0,
    },
    { run_id: "wf_1", totals: { agents: 2, tokens: 1_000, tool_calls: 1, errors: 0 }, agents: [], not_listed: 2 },
  ],
};

const all = (root: ParentNode, id: string): HTMLElement[] => Array.from(root.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));

afterEach(cleanup);

describe("ConvWorkflowRuns", () => {
  it("renders nothing for a session without workflow agents", () => {
    expect(render(<ConvWorkflowRuns />).container.firstChild).toBeNull();
  });

  it("is one folded line, then a row per run, then the agents of the one that is opened", () => {
    const { container } = render(<ConvWorkflowRuns workflows={WORKFLOWS} />);
    const head = all(container, "convview-workflows-head")[0]!;
    expect(head.textContent).toBe("Agents of workflows3");
    expect(all(container, "convview-workflow-run")).toHaveLength(0);

    fireEvent.click(head);
    const runs = all(container, "convview-workflow-run");
    expect(runs.map((r) => r.querySelector(".kb-convsub__name")?.textContent)).toEqual(["two-steps", "wf_1"]);
    expect(container.textContent).toContain("2 agents not counted yet, or not to their end.");
    expect(all(container, "convview-workflow-agent")).toHaveLength(0);

    // A run whose agents were left out for room has nothing to open.
    const toggles = all(container, "convview-workflow-toggle");
    expect(toggles).toHaveLength(1);
    fireEvent.click(toggles[0]!);
    const agents = all(container, "convview-workflow-agent").map((a) => a.textContent);
    expect(agents[0]).toContain("tried again");
    expect(agents[1]).toContain("finished");
    fireEvent.click(all(container, "convview-workflow-toggle")[0]!);
    expect(all(container, "convview-workflow-agent")).toHaveLength(0);
  });
});
