// The agents of the session's workflows, below the strip of its other agents: one row per run, and
// the run's agents behind a toggle. All of it is what the last capture says (names, counts, how
// each ended), so nothing here is live and no transcript can be opened. Every string is a text node.

import { useContext, useId, useState, type ReactElement } from "react";
import type { WorkflowAgent } from "../../api/generated/WorkflowAgent";
import type { WorkflowAgents } from "../../api/generated/WorkflowAgents";
import type { WorkflowAgentState } from "../../api/generated/WorkflowAgentState";
import type { WorkflowRun } from "../../api/generated/WorkflowRun";
import type { WorkflowTotals } from "../../api/generated/WorkflowTotals";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { keepFocus } from "./ConvText";
import { compactCount, countLabel } from "./convSubagents";
import "./convSubagents.css";

const STATE_WORDS: Record<WorkflowAgentState, string> = {
  finished: "finished",
  failed: "failed",
  retried: "tried again",
  stopped: "stopped",
  open: "no end recorded",
};

function Facts({ of }: { of: Pick<WorkflowTotals, "tokens" | "tool_calls" | "errors"> }): ReactElement {
  return (
    <>
      <span>{countLabel(of.tool_calls, "tool call")}</span>
      {of.errors > 0 ? <span className="kb-convsub__err">{countLabel(of.errors, "error")}</span> : null}
      <span title={`${of.tokens} tokens`}>{compactCount(of.tokens)} tokens</span>
    </>
  );
}

function AgentRow({ agent }: { agent: WorkflowAgent }): ReactElement {
  const name = agent.label ?? agent.agent_id;
  return (
    <li className="kb-convsub__card" data-testid="convview-workflow-agent">
      <span className="kb-convsub__name" title={name}>
        {name}
      </span>
      <span className="kb-convsub__facts">
        <span {...(agent.state === "failed" ? { className: "kb-convsub__err" } : {})}>{STATE_WORDS[agent.state] ?? agent.state}</span>
        {agent.phase ? <span>{agent.phase}</span> : null}
        <Facts of={agent} />
      </span>
    </li>
  );
}

function RunRow({ run, open, onToggle }: { run: WorkflowRun; open: boolean; onToggle: () => void }): ReactElement {
  const listId = useId();
  const phone = useContext(ConvPhoneContext);
  const name = run.name ?? run.run_id;
  return (
    <li className="kb-convsub__card" data-testid="convview-workflow-run" {...(open ? { "data-turns": "open" } : {})}>
      <span className="kb-convsub__name" title={name}>
        {name}
      </span>
      <span className="kb-convsub__facts">
        <span>{countLabel(run.totals.agents, "agent")}</span>
        <Facts of={run.totals} />
      </span>
      {run.agents.length > 0 ? (
        <span className="kb-convsub__acts">
          <button
            type="button"
            className="kb-convsub__toggle"
            data-testid="convview-workflow-toggle"
            aria-expanded={open}
            aria-controls={open ? listId : undefined}
            aria-label={`${open ? "Hide" : "Show"} agents of ${name}`}
            onMouseDown={keepFocus}
            onClick={onToggle}
          >
            <ConvIcon name="chevron" phone={phone} />
            {open ? "Hide agents" : "Show agents"}
          </button>
        </span>
      ) : null}
      {open ? (
        <ul className="kb-convsub__list" id={listId} data-reading="">
          {run.agents.map((a) => (
            <AgentRow key={a.agent_id} agent={a} />
          ))}
        </ul>
      ) : null}
    </li>
  );
}

export function ConvWorkflowRuns({ workflows }: { workflows?: WorkflowAgents }): ReactElement | null {
  const [open, setOpen] = useState(false);
  // One run at a time: an open one takes a row of its own and most of the strip's height.
  const [shown, setShown] = useState<string | null>(null);
  const listId = useId();
  const phone = useContext(ConvPhoneContext);
  if (!workflows) return null;
  return (
    <div className="kb-convsub" data-testid="convview-workflows" role="group" aria-label="Agents of workflows">
      <button
        type="button"
        className="kb-convsub__head"
        data-testid="convview-workflows-head"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        onMouseDown={keepFocus}
        onClick={() => setOpen((v) => !v)}
      >
        <ConvIcon name="chevron" phone={phone} />
        <span className="kb-convsub__title">Agents of workflows</span>
        <span className="kb-convsub__count">{workflows.totals.agents}</span>
      </button>
      {open ? (
        <ul className="kb-convsub__list" id={listId} {...(shown !== null ? { "data-reading": "" } : {})}>
          {workflows.runs.map((r) => (
            <RunRow
              key={r.run_id}
              run={r}
              open={shown === r.run_id}
              onToggle={() => setShown((v) => (v === r.run_id ? null : r.run_id))}
            />
          ))}
          {workflows.waiting > 0 ? (
            <li className="kb-convsub__card">{countLabel(workflows.waiting, "agent")} not counted yet, or not to their end.</li>
          ) : null}
        </ul>
      ) : null}
    </div>
  );
}
