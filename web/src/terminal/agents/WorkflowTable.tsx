// AGENTSUI, AGENTVIEW - what became of a workflow, on its line in the conversation: how it ended, and a button that shows
// its agents in the Agents tab. The transcript has only its name; the rest comes from the list of the terminal's agents,
// by the task id the two share, so it is there while the terminal is. Without that answer the line is as it always was.

import { useContext, type ReactElement } from "react";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import { ConvPhoneContext } from "../convview/ConvIcon";
import { keepFocus } from "../convview/ConvText";
import { TermRailContext } from "../rail/context";
import { AgentsFeedContext } from "./agentsContext";
import { runEndText, runOfTask, span } from "./agentsModel";
import { showRunInTab } from "./agentsTab";
import "./agents.css";

/** The run of this task, once it has ended: a run that goes on has no task id yet. */
function useRun(taskId: string | null): { run: TermAgentRun; termId: string; sid: string } | null {
  const feed = useContext(AgentsFeedContext);
  const run = runOfTask(feed?.agents.answer ?? null, taskId);
  return feed !== null && run !== null ? { run, termId: feed.termId, sid: feed.sid } : null;
}

/** For the folded line: "completed \u00b7 2 failed \u00b7 3 finished". */
export function WorkflowEnd({ taskId }: { taskId: string | null }): ReactElement | null {
  const found = useRun(taskId);
  if (found === null) return null;
  return (
    <span className="kb-agents__end" data-testid="workflow-end" data-failed={(found.run.counts?.failed ?? 0) > 0 ? "" : undefined}>
      {runEndText(found.run)}
    </span>
  );
}

export function WorkflowAgents({ taskId }: { taskId: string | null }): ReactElement | null {
  const phone = useContext(ConvPhoneContext);
  const { openTab } = useContext(TermRailContext);
  const found = useRun(taskId);
  if (found === null) return null;
  const { run, termId, sid } = found;
  return (
    <div className="kb-agents kb-agents--card" {...(phone ? { "data-phone": "" } : {})}>
      <WorkflowEnd taskId={taskId} />
      {run.duration_ms === undefined ? null : <span className="kb-agents__took">{`took ${span(run.duration_ms / 1000)}`}</span>}
      {openTab === undefined ? null : (
        <button
          type="button"
          className="kb-agents__see"
          data-testid="workflow-see"
          onMouseDown={keepFocus}
          onClick={(e) => {
            showRunInTab(termId, sid, run.id);
            openTab("agents", e.currentTarget);
          }}
        >
          See its agents
        </button>
      )}
    </div>
  );
}
