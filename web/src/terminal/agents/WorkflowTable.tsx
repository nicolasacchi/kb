// AGENTSUI - what became of a workflow, on its line in the conversation: how it ended, and on a press a table of its
// agents, failures first. The transcript has only its name; the rest comes from the list of the terminal's agents, by
// the task id the two share, so it is there while the terminal is. Without that answer the line is as it always was.

import { useContext, useState, type ReactElement } from "react";
import type { TermAgent } from "../../api/generated/TermAgent";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import { useRunAgents } from "../../hooks/useTermAgents";
import { ConvIcon, ConvPhoneContext } from "../convview/ConvIcon";
import { keepFocus } from "../convview/ConvText";
import { ConvOpenedContext } from "../convview/ConvToolLine";
import { AgentsFeedContext } from "./agentsContext";
import { runEndText, runOfTask, runName, shortModel, span, stateText, tableRows, tokens, tryText } from "./agentsModel";
import "./agents.css";

/** The run of this task, once it has ended: a run that goes on has no task id yet. */
function useRun(taskId: string | null): { run: TermAgentRun; termId: string; sid: string } | null {
  const feed = useContext(AgentsFeedContext);
  const run = runOfTask(feed?.agents.answer ?? null, taskId);
  return feed !== null && run !== null ? { run, termId: feed.termId, sid: feed.sid } : null;
}

/** For the folded line: "completed · 2 failed · 3 finished". */
export function WorkflowEnd({ taskId }: { taskId: string | null }): ReactElement | null {
  const found = useRun(taskId);
  if (found === null) return null;
  return (
    <span className="kb-agents__end" data-testid="workflow-end" data-failed={(found.run.counts?.failed ?? 0) > 0 ? "" : undefined}>
      {runEndText(found.run)}
    </span>
  );
}

export function WorkflowAgents({ taskId, hitKey }: { taskId: string | null; hitKey: string }): ReactElement | null {
  const phone = useContext(ConvPhoneContext);
  // A windowed list unmounts the rows out of sight: they come back as they were left.
  const kept = useContext(ConvOpenedContext);
  const keptKey = `${hitKey}:agents`;
  const [open, setOpen] = useState(() => kept?.get(keptKey) ?? false);
  const found = useRun(taskId);
  if (found === null) return null;
  const { run } = found;
  const took = run.duration_ms === undefined ? "" : ` · took ${span(run.duration_ms / 1000)}`;
  const toggle = (): void => {
    kept?.set(keptKey, !open);
    setOpen(!open);
  };
  return (
    <div className="kb-agents kb-agents--card" {...(phone ? { "data-phone": "" } : {})}>
      <button type="button" className="kb-agents__fold" data-testid="workflow-toggle" aria-expanded={open} onMouseDown={keepFocus} onClick={toggle}>
        <ConvIcon name="chevron" phone={phone} />
        <span>
          <WorkflowEnd taskId={taskId} />
          {took}
        </span>
      </button>
      {open ? <RunTable run={run} termId={found.termId} sid={found.sid} /> : null}
    </div>
  );
}

function RunTable({ run, termId, sid }: { run: TermAgentRun; termId: string; sid: string }): ReactElement {
  const { full, failed } = useRunAgents(termId, sid, run);
  if (full === null) return <p className="kb-agents__note">{failed ? "The agents of this run could not be read." : "Loading agents..."}</p>;
  const rows = tableRows(full);
  const phases = rows.some((a) => a.phase !== undefined);
  // An agent that never started, or whose file is gone, has no row: the table then says less than the counts.
  // By name: a count can also be a part of another one.
  const c = full.counts;
  const counted = c ? c.open + c.finished + c.failed + c.stopped + c.no_end : rows.length;
  return (
    <>
      <div className="kb-agents__tablewrap" role="region" aria-label={`Agents of ${runName(run)}`} tabIndex={0}>
        <table className="kb-agents__table" data-testid="workflow-table">
          <thead>
            <tr>
              <th scope="col">Agent</th>
              {phases ? <th scope="col">Phase</th> : null}
              <th scope="col">State</th>
              <th scope="col">Model</th>
              <th scope="col" title="The size of its context at the end">
                Context
              </th>
              <th scope="col">Time</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((a) => (
              <TableRow key={a.id} a={a} phases={phases} />
            ))}
          </tbody>
        </table>
      </div>
      {counted > rows.length ? <p className="kb-agents__note">{`${counted - rows.length} more are not listed.`}</p> : null}
    </>
  );
}

function TableRow({ a, phases }: { a: TermAgent; phases: boolean }): ReactElement {
  const again = tryText(a.tries);
  return (
    <tr data-testid="workflow-agent" data-state={a.state}>
      <th scope="row">{a.label}</th>
      {phases ? <td>{a.phase ?? ""}</td> : null}
      <td className="kb-agents__state">{again === "" ? stateText(a) : `${stateText(a)}, ${again}`}</td>
      <td title={a.model}>{a.model === undefined ? "" : shortModel(a.model)}</td>
      <td className="kb-agents__num">{a.context_tokens === undefined ? "" : tokens(a.context_tokens)}</td>
      <td className="kb-agents__num">{a.duration_ms === undefined ? "" : span(a.duration_ms / 1000)}</td>
    </tr>
  );
}
