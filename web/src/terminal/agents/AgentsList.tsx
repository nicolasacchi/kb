// AGENTSUI - the agents of a session, one row each: what it does now or how it ended, since when, and small
// figures. The runs that go on (or ended a short while ago) by phase, then the agents the session started itself,
// then everything older under one line. Finished ones are folded.
//
// Mounted only while the list is on screen, which is what makes the poll fast. A press on a row opens that agent's
// turns: under the row on the desktop (one at a time, so one more poll at most), on a page of its own on the phone
// (`onOpen`, the owner's sheet). Every string of an agent is a text node.

import { Fragment, lazy, Suspense, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import type { TermAgent } from "../../api/generated/TermAgent";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import type { TermAgentState } from "../../api/generated/TermAgentState";
import { useNowTick } from "../../hooks/useNowTick";
import { useRunAgents, useTermAgents } from "../../hooks/useTermAgents";
import { ConvIcon } from "../convview/ConvIcon";
import { keepFocus } from "../convview/ConvText";
import type { LinkCtx } from "../convview/convLinks";
import type { SidecarReader, SubagentCard } from "../convview/convSubagents";
import { CapturedLink } from "./CapturedLink";
import {
  agentFacts,
  clockOf,
  earlierText,
  groupAgents,
  runEndText,
  runName,
  runText,
  shortModel,
  splitAnswer,
  type AgentGroup,
  type AgentOrder,
  type AgentPlace,
  type AgentRow,
  type HeldPlace,
  type HeldRow,
} from "./agentsModel";
import "./agents.css";

/** The turns bring the whole turn list with them: loaded when a first agent is opened. */
const AgentTurns = lazy(() => import("./AgentTurns"));

/** What every part of the panel needs to know of where it is. */
export interface AgentsWhere {
  termId: string;
  sid: string;
  phone: boolean;
  /** Outside a Conversation view (the Now tab, the phone's sheets). */
  skin: boolean;
  linkCtx?: LinkCtx | undefined;
  harness?: string | undefined;
  /** The captured subagents of the session: one that is the same agent lends its transcript link. */
  cards?: readonly SubagentCard[] | undefined;
  reader?: SidecarReader | null | undefined;
}

/** An agent whose turns are open. The row is kept as it was last seen: the list may stop sending it. */
export interface OpenAgent extends HeldRow, HeldPlace {
  row: AgentRow;
}

function Mark({ state }: { state: TermAgentState }): ReactElement {
  // The words say the state; the mark only makes a row quick to find.
  if (state === "open") return <StateMark state="working" still decorative />;
  if (state === "finished") return <Icon.Check width={12} height={12} aria-hidden="true" focusable={false} />;
  if (state === "failed") return <Icon.Warn width={12} height={12} aria-hidden="true" focusable={false} />;
  return <StateMark state={state === "stopped" ? "ended" : "idle"} still decorative />;
}

/** The turns of the open agent, with the link to its captured transcript when there is one. */
export function AgentDetail({ where, row }: { where: AgentsWhere; row: AgentRow }): ReactElement {
  const { agent } = row;
  return (
    <>
      <CapturedLink agent={agent} cards={where.cards} reader={where.reader ?? null} />
      <Suspense fallback={<p className="kb-agents__note">Loading turns...</p>}>
        <AgentTurns
          key={row.key}
          termId={where.termId}
          sid={where.sid}
          run={row.run}
          agent={agent.id}
          name={agent.label}
          state={agent.state}
          phone={where.phone}
          skin={where.skin}
          linkCtx={where.linkCtx}
          harness={where.harness}
        />
      </Suspense>
    </>
  );
}

interface Shared {
  where: AgentsWhere;
  order: AgentOrder;
  opened: OpenAgent | null;
  onOpen(next: OpenAgent | null): void;
  /** The part of the list these rows are in. */
  place: AgentPlace;
  asOf: number;
  now: number;
  /** The label of an agent of the answer, for "started by". */
  labelOf(id: string): string;
}

function Row({ row, s }: { row: AgentRow; s: Shared }): ReactElement {
  const { agent } = row;
  const { phone } = s.where;
  const f = agentFacts(agent, s.asOf, s.now);
  const open = !phone && s.opened?.key === row.key;
  const figures = agent.parent !== undefined ? [...f.figures, `started by ${s.labelOf(agent.parent)}`] : f.figures;
  const inside = (
    <>
      <span className="kb-agents__mark">
        <Mark state={agent.state} />
      </span>
      <span className="kb-agents__name" title={agent.label}>
        {agent.label}
      </span>
      {agent.model !== undefined ? (
        <span className="kb-agents__model" title={agent.model}>
          {shortModel(agent.model)}
        </span>
      ) : null}
      <span className="kb-agents__doing" title={f.doing} data-testid="agent-doing">
        {f.doing}
      </span>
      <span className="kb-agents__age" data-testid="agent-age">
        {f.age}
      </span>
      {/* Always there: a figure that arrives moves no row. */}
      <span className="kb-agents__figures" data-testid="agent-figures" title={figures.join(" · ")}>
        {figures.join(" · ")}
      </span>
    </>
  );
  return (
    <li className="kb-agents__item" data-testid="agent-row" data-agent={agent.id} data-state={agent.state}>
      {agent.readable ? (
        <button
          type="button"
          className="kb-agents__row"
          data-testid="agent-open"
          {...(phone ? { "aria-haspopup": "dialog" as const } : { "aria-expanded": open })}
          onMouseDown={keepFocus}
          onClick={() => s.onOpen(open ? null : { key: row.key, run: row.run, place: s.place, state: agent.state, row })}
        >
          {inside}
        </button>
      ) : (
        <div className="kb-agents__row kb-agents__row--still">{inside}</div>
      )}
      {open ? (
        <div className="kb-agents__detail">
          <AgentDetail where={s.where} row={row} />
        </div>
      ) : null}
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

/** A line that shows more under it. */
function Fold({ text, id, phone, children }: { text: string; id: string; phone: boolean; children(): ReactNode }): ReactElement {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="kb-agents__fold" data-testid={id} aria-expanded={open} onMouseDown={keepFocus} onClick={() => setOpen(!open)}>
        <ConvIcon name="chevron" phone={phone} />
        <span>{text}</span>
      </button>
      {open ? children() : null}
    </>
  );
}

function Groups({ groups, s }: { groups: readonly AgentGroup[]; s: Shared }): ReactElement {
  return (
    <>
      {groups.map((g) => (
        <Fragment key={g.title}>
          {g.title !== "" ? <p className="kb-agents__phase">{g.title}</p> : null}
          <Rows rows={g.rows} s={s} />
          {g.finished.length > 0 ? (
            <Fold text={`${g.finished.length} finished`} id="agents-finished" phone={s.where.phone}>
              {() => <Rows rows={g.finished} s={s} />}
            </Fold>
          ) : null}
        </Fragment>
      ))}
    </>
  );
}

const groupsOf = (s: Shared, run: string | undefined, phases: readonly string[], agents: readonly TermAgent[]): AgentGroup[] =>
  groupAgents(s.order, run, phases, agents, s.opened);

/** The agents of one run. Those of an older one are asked for only when it is opened, unless the list has them. */
function RunAgents({ run, s }: { run: TermAgentRun; s: Shared }): ReactElement {
  const { full, failed } = useRunAgents(s.where.termId, s.where.sid, run);
  if (full === null) return <p className="kb-agents__note">{failed ? "The agents of this run could not be read." : "Loading agents..."}</p>;
  return <Groups groups={groupsOf(s, run.id, full.phases, full.agents)} s={s} />;
}

/** "read 2 s ago": of the last answer, so a daemon that stopped answering shows. */
function ReadAgo({ receivedAt }: { receivedAt: number }): ReactElement {
  const now = useNowTick(1_000);
  const secs = Math.max(0, Math.floor((now - receivedAt) / 1000));
  return <span className="kb-agents__read">{secs < 60 ? `read ${secs} s ago` : `read ${Math.floor(secs / 60)} min ago`}</span>;
}

export interface AgentsListProps {
  where: AgentsWhere;
  working: boolean;
  order: AgentOrder;
  opened: OpenAgent | null;
  onOpen(next: OpenAgent | null): void;
}

export function AgentsList({ where, working, order, opened, onOpen }: AgentsListProps): ReactElement {
  const { answer, receivedAt } = useTermAgents(where.termId, where.sid, { working, list: true });
  const nowMs = useNowTick(5_000);
  if (answer === null) return <p className="kb-agents__note">The agents cannot be read now.</p>;
  const now = clockOf(answer.as_of_unix, receivedAt, nowMs);
  const labelOf = (id: string): string => answer.direct.find((a) => a.id === id || a.earlier_ids.includes(id))?.label ?? "another agent";
  const s: Shared = { where, order, opened, onOpen, place: "now", asOf: answer.as_of_unix, now, labelOf };
  const older: Shared = { ...s, place: "earlier" };
  const { runs, earlierRuns, direct, earlierDirect } = splitAnswer(order, answer, now, opened);
  const nothing = answer.runs.length === 0 && answer.direct.length === 0;
  return (
    <div className="kb-agents__list" data-testid="agents-list">
      {runs.map((r) => (
        <section key={r.id} className="kb-agents__run" data-testid="agents-run" data-status={r.status} aria-label={`Workflow ${runName(r)}`}>
          <p className="kb-agents__runhead">
            <span className="kb-agents__runname">{runName(r)}</span>
            <span className="kb-agents__dim">{runText(r, now)}</span>
          </p>
          <RunAgents run={r} s={s} />
        </section>
      ))}
      {direct.length > 0 ? (
        <section className="kb-agents__run" data-testid="agents-direct" aria-label="Started by the agent itself">
          {answer.runs.length > 0 ? (
            <p className="kb-agents__runhead">
              <span className="kb-agents__runname">Started by the agent itself</span>
            </p>
          ) : null}
          <Groups groups={groupsOf(s, undefined, [], direct)} s={s} />
        </section>
      ) : null}
      {earlierDirect.length > 0 ? (
        <Fold text={`${earlierDirect.length} earlier ${earlierDirect.length === 1 ? "agent" : "agents"}`} id="agents-earlier-direct" phone={where.phone}>
          {() => <Groups groups={groupsOf(older, undefined, [], earlierDirect)} s={older} />}
        </Fold>
      ) : null}
      {earlierRuns.length > 0 ? (
        <Fold text={earlierText(earlierRuns)} id="agents-earlier" phone={where.phone}>
          {() => (
            <div className="kb-agents__earlier">
              {earlierRuns.map((r) => (
                <Fold key={r.id} text={`${runName(r)} · ${runEndText(r)}`} id="agents-earlier-run" phone={where.phone}>
                  {() => <RunAgents run={r} s={older} />}
                </Fold>
              ))}
            </div>
          )}
        </Fold>
      ) : null}
      {nothing ? <p className="kb-agents__note">No agents so far.</p> : null}
      {answer.partial ? <p className="kb-agents__note">Some figures are still being read.</p> : null}
      {answer.more > 0 ? (
        <p className="kb-agents__note" data-testid="agents-more">
          {`This list is not complete: ${answer.more} older files are left out.`}
        </p>
      ) : null}
      <p className="kb-agents__note">
        <ReadAgo receivedAt={receivedAt} />
      </p>
    </div>
  );
}
