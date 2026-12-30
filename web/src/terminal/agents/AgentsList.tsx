// AGENTSUI, AGENTVIEW - the agents of a session, one row each: who it is and for how long, and under it what it does
// now or how it ended. The workflows that run and the newest one stand open, phase by phase in the order of the
// phases; then the agents the session started itself; the older workflows are one closed line. Finished agents are
// folded, and so is a phase in which all have finished.
//
// The list is in the Agents tab only, and mounted only while that is on screen, which is what makes the poll fast. A
// press on a row opens that agent in the tab (`AgentsRail.tsx`), or, while one is open larger beside it, there. Nothing
// moves by itself: a poll changes the words of a row, and only a state that changed moves it. Every string of an agent
// is a text node.

import { useEffect, useRef, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import type { TermAgentsAnswer } from "../../api/generated/TermAgentsAnswer";
import type { TermAgentState } from "../../api/generated/TermAgentState";
import { useNowTick } from "../../hooks/useNowTick";
import { useRunAgents, type TermAgents } from "../../hooks/useTermAgents";
import { ConvIcon } from "../convview/ConvIcon";
import type { LinkCtx } from "../convview/convLinks";
import type { SidecarReader, SubagentCard } from "../convview/convSubagents";
import { isAgent, type AgentRef } from "./agentLarge";
import { EARLIER_FOLD, runFold, setFold, shownInTab, useAgentsTab, type AgentsTabState, type TabAgent } from "./agentsTab";
import {
  clockOf,
  earlierText,
  groupAgents,
  phaseText,
  rowLine,
  rowTime,
  runEndText,
  runName,
  runText,
  span,
  splitRuns,
  tryText,
  type AgentGroup,
  type AgentRow,
  type HeldRow,
} from "./agentsModel";
import "./agents.css";

export const AGENTS_NONE = "No agents so far.";
export const RUN_UNREADABLE = "The agents of this workflow could not be read.";

/** What every part that shows an agent needs to know of where it is. */
export interface AgentsWhere {
  termId: string;
  sid: string;
  phone: boolean;
  /** Outside a Conversation view (the tab, the large view, the phone's sheets). */
  skin: boolean;
  linkCtx?: LinkCtx | undefined;
  harness?: string | undefined;
  /** The agents of the last save: one that is the same agent lends its transcript link. */
  cards?: readonly SubagentCard[] | undefined;
  reader?: SidecarReader | null | undefined;
}

export function StateGlyph({ state }: { state: TermAgentState }): ReactElement {
  // The words say the state; the mark only makes a row quick to find.
  if (state === "open") return <StateMark state="working" still decorative />;
  if (state === "finished") return <Icon.Check width={12} height={12} aria-hidden="true" focusable={false} />;
  if (state === "failed") return <Icon.Warn width={12} height={12} aria-hidden="true" focusable={false} />;
  return <StateMark state={state === "stopped" ? "ended" : "idle"} still decorative />;
}

interface Shared {
  termId: string;
  sid: string;
  phone: boolean;
  tab: AgentsTabState;
  /** The row that keeps the place it had when it was opened, while it is open larger beside the list. */
  held: HeldRow | null;
  /** The agent that is open larger, which its row says. */
  shown: AgentRef | null;
  onOpen(next: TabAgent, from: HTMLElement): void;
  asOf: number;
  now: number;
}

/** The second line of a row, and of "Doing now": the words are cut off where there is no room, the figure behind them is not. */
export function RowWords({ line }: { line: ReturnType<typeof rowLine> }): ReactElement {
  return (
    <>
      <span className="kb-agents__words">{line.text}</span>
      {line.tail !== "" ? <span className="kb-agents__tail">{line.tail}</span> : null}
    </>
  );
}

function Row({ row, s }: { row: AgentRow; s: Shared }): ReactElement {
  const { agent } = row;
  const line = rowLine(agent, s.asOf);
  const larger = s.shown !== null && isAgent(agent, row.run, s.shown);
  const again = tryText(agent.tries);
  const inside = (
    <>
      <span className="kb-agents__mark">
        <StateGlyph state={agent.state} />
      </span>
      <span className="kb-agents__name" title={agent.label}>
        <span className="kb-agents__label">{agent.label}</span>
        {again !== "" ? <span className="kb-agents__try">{again}</span> : null}
      </span>
      <span className="kb-agents__time" data-testid="agent-time">
        {rowTime(agent, s.now)}
      </span>
      {/* Always there, in one line: what it says changes, its height does not. */}
      <span className="kb-agents__doing" data-testid="agent-doing" title={[line.text, line.tail].join(" ").trim()} {...(line.warn ? { "data-warn": "" } : {})}>
        <RowWords line={line} />
      </span>
    </>
  );
  return (
    <li className="kb-agents__item" data-testid="agent-row" data-agent={agent.id} data-state={agent.state} {...(larger ? { "data-larger": "" } : {})}>
      {agent.readable ? (
        <button
          type="button"
          className="kb-agents__row"
          data-testid="agent-open"
          data-key={row.key}
          {...(s.shown !== null ? { "aria-current": larger } : {})}
          onClick={(e) => s.onOpen({ key: row.key, run: row.run, agent: agent.id }, e.currentTarget)}
        >
          {inside}
        </button>
      ) : (
        <div className="kb-agents__row">{inside}</div>
      )}
    </li>
  );
}

function Rows({ rows, s }: { rows: readonly AgentRow[]; s: Shared }): ReactElement | null {
  if (rows.length === 0) return null;
  return (
    <ul className="kb-agents__rows" role="list">
      {rows.map((r) => (
        <Row key={r.key} row={r} s={s} />
      ))}
    </ul>
  );
}

/** A line that shows more under it. Closed until it is pressed, and then as it was left. */
function Fold({ text, name, id, s, children }: { text: ReactNode; name: string; id: string; s: Shared; children(): ReactNode }): ReactElement {
  const open = s.tab.folds.get(id) === true;
  return (
    <>
      <button type="button" className="kb-agents__fold" data-testid={name} aria-expanded={open} onClick={() => setFold(s.termId, s.sid, id, !open)}>
        <ConvIcon name="chevron" phone={s.phone} />
        <span className="kb-agents__foldtext">{text}</span>
      </button>
      {open ? children() : null}
    </>
  );
}

/** "2 Check · 3 running, 1 failed". */
function PhaseWords({ g }: { g: AgentGroup }): ReactElement {
  return (
    <>
      <span className="kb-agents__phasename">{`${g.n} ${g.title}`}</span>
      {` \u00b7 ${phaseText(g)}`}
    </>
  );
}

function Group({ g, id, s }: { g: AgentGroup; id: string; s: Shared }): ReactElement {
  // The rows that stood here while the phase still worked. When its last agent finishes, they stay until the tab is
  // opened again: a phase does not close under the reader.
  const stood = useRef<ReadonlySet<string> | null>(null);
  if (g.rows.length > 0) stood.current = new Set(g.rows.map((r) => r.key));
  const all = g.rows.length === 0;
  const rows = all ? g.finished.filter((r) => stood.current?.has(r.key) === true) : g.rows;
  const finished = all ? g.finished.filter((r) => stood.current?.has(r.key) !== true) : g.finished;
  if (rows.length === 0) {
    return (
      <Fold text={g.n === 0 ? `${finished.length} finished` : <PhaseWords g={g} />} name={g.n === 0 ? "agents-finished" : "agents-phase"} id={id} s={s}>
        {() => <Rows rows={finished} s={s} />}
      </Fold>
    );
  }
  return (
    <>
      {g.n > 0 ? (
        <p className="kb-agents__phase" data-testid="agents-phase">
          <PhaseWords g={g} />
        </p>
      ) : null}
      <Rows rows={rows} s={s} />
      {finished.length > 0 ? (
        <Fold text={`${finished.length} finished`} name="agents-finished" id={`${id}:finished`} s={s}>
          {() => <Rows rows={finished} s={s} />}
        </Fold>
      ) : null}
    </>
  );
}

function Groups({ groups, run, s }: { groups: readonly AgentGroup[]; run: string | undefined; s: Shared }): ReactElement {
  return (
    <>
      {groups.map((g) => (
        <Group key={g.title} g={g} id={`phase:${run ?? ""}:${g.title}`} s={s} />
      ))}
    </>
  );
}

/** The agents of one workflow. Those of an older one are asked for only when it is opened, unless the list has them. */
function RunAgents({ run, s }: { run: TermAgentRun; s: Shared }): ReactElement {
  const { full, failed } = useRunAgents(s.termId, s.sid, run);
  if (full === null) return <p className="kb-agents__note">{failed ? RUN_UNREADABLE : "Loading agents"}</p>;
  return <Groups groups={groupAgents(s.tab.order, run.id, full.phases, full.agents, s.held)} run={run.id} s={s} />;
}

function RunSaid({ run }: { run: TermAgentRun }): ReactElement | null {
  if (run.status !== "failed" || !run.said) return null;
  return (
    <p className="kb-agents__runsaid" data-testid="agents-run-said">
      {run.said}
    </p>
  );
}

export interface AgentsListProps {
  termId: string;
  sid: string;
  phone: boolean;
  agents: TermAgents;
  answer: TermAgentsAnswer;
  /** The agent that is open larger beside the list; null for none. */
  shown: AgentRef | null;
  onOpen(next: TabAgent, from: HTMLElement): void;
}

export function AgentsList({ termId, sid, phone, agents, answer, shown, onOpen }: AgentsListProps): ReactElement {
  const nowMs = useNowTick(5_000);
  const tab = useAgentsTab(termId, sid);
  const root = useRef<HTMLDivElement>(null);
  // Workflows that stood open while the list is looked at stay so when a newer one begins.
  const stood = useRef<ReadonlySet<string>>(new Set());
  const { runs, earlier } = splitRuns(answer, stood.current);
  stood.current = new Set(runs.map((r) => r.id));
  const now = clockOf(answer.as_of_unix, agents.receivedAt, nowMs);

  // The row of an agent that is open larger keeps the place it had then.
  const heldRow = useRef<{ of: AgentRef; row: HeldRow } | null>(null);
  if (shown === null) heldRow.current = null;
  else if (heldRow.current === null || heldRow.current.of.agent !== shown.agent || heldRow.current.of.run !== shown.run) {
    const agent = (shown.run === undefined ? answer.direct : (answer.runs.find((r) => r.id === shown.run)?.agents ?? [])).find((a) => isAgent(a, shown.run, shown));
    heldRow.current = agent === undefined ? null : { of: shown, row: { key: tab.order.key(shown.run, agent), state: agent.state } };
  }

  // "See its agents": the workflow comes into view once.
  const { show } = tab;
  useEffect(() => {
    if (show === null) return;
    const at = [...(root.current?.querySelectorAll<HTMLElement>("[data-run]") ?? [])].find((el) => el.dataset.run === show.run);
    at?.scrollIntoView?.({ block: "start" });
    shownInTab(termId, sid, show.n);
  }, [show, termId, sid]);

  const s: Shared = { termId, sid, phone, tab, held: heldRow.current?.row ?? null, shown, onOpen, asOf: answer.as_of_unix, now };
  const nothing = answer.runs.length === 0 && answer.direct.length === 0;
  const silent = agents.stale === true ? Math.max(0, Math.floor((nowMs - agents.receivedAt) / 1000)) : 0;
  return (
    <div ref={root} className="kb-agents__list" data-testid="agents-list">
      {runs.map((r) => (
        <section key={r.id} className="kb-agents__run" data-testid="agents-run" data-run={r.id} data-status={r.status} aria-label={`Workflow ${runName(r)}`}>
          <header className="kb-agents__runhead">
            <h3 className="kb-agents__h">{runName(r)}</h3>
            <span className="kb-agents__dim" data-testid="agents-run-state">
              {runText(r, now)}
            </span>
          </header>
          <RunSaid run={r} />
          <RunAgents run={r} s={s} />
        </section>
      ))}
      {answer.direct.length > 0 ? (
        <section className="kb-agents__run" data-testid="agents-direct" aria-label="Started directly">
          {/* With no workflow there is nothing to tell them apart from. */}
          {answer.runs.length > 0 ? (
            <header className="kb-agents__runhead">
              <h3 className="kb-agents__h">Started directly</h3>
            </header>
          ) : null}
          <Groups groups={groupAgents(tab.order, undefined, [], answer.direct, s.held)} run={undefined} s={s} />
        </section>
      ) : null}
      {earlier.length > 0 ? (
        <Fold text={earlierText(earlier)} name="agents-earlier" id={EARLIER_FOLD} s={s}>
          {() => (
            <div className="kb-agents__earlier">
              {earlier.map((r) => (
                <div key={r.id} data-run={r.id} data-testid="agents-earlier-item">
                  <Fold text={`${runName(r)} \u00b7 ${runEndText(r)}`} name="agents-earlier-run" id={runFold(r.id)} s={s}>
                    {() => (
                      <>
                        <RunSaid run={r} />
                        <RunAgents run={r} s={s} />
                      </>
                    )}
                  </Fold>
                </div>
              ))}
            </div>
          )}
        </Fold>
      ) : null}
      {nothing ? <p className="kb-agents__note">{AGENTS_NONE}</p> : null}
      {answer.partial ? <p className="kb-agents__note">Some figures are still being read.</p> : null}
      {answer.more > 0 ? (
        <p className="kb-agents__note" data-testid="agents-more">
          {`${answer.more} older ${answer.more === 1 ? "file is" : "files are"} left out.`}
        </p>
      ) : null}
      {agents.stale === true ? (
        <p className="kb-agents__note" role="status" data-testid="agents-stale">
          {`The agents cannot be read now. Last read ${span(silent)} ago.`}
        </p>
      ) : null}
    </div>
  );
}
