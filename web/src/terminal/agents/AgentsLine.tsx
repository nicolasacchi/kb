// AGENTSUI - the one line that says what the session's agents do ("Agents 3 running · 7 finished"), and the list it
// opens: under the line on the desktop, as a bottom sheet on the phone, where a row then opens that agent's turns on
// a full page over the list. Back closes the page first (the list under it stays mounted, at its place), then the list.
//
// Two places have it: above the message field of the Conversation view, and the Now tab. It is there while an agent
// runs and for ten minutes after the last one ended; an open list stays until it is closed. Nothing is stored.

import { useId, useMemo, useRef, useState, type KeyboardEvent, type ReactElement, type SyntheticEvent } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useNowTick } from "../../hooks/useNowTick";
import { useTermAgentRun, type TermAgents } from "../../hooks/useTermAgents";
import { ConvIcon } from "../convview/ConvIcon";
import { keepFocus } from "../convview/ConvText";
import { FullscreenPortal } from "../FullscreenPortal";
import { AgentDetail, AgentsList, type AgentsWhere, type OpenAgent } from "./AgentsList";
import { agentFacts, AgentOrder, clockOf, findAgent, lineParts, shortModel, type LinePart } from "./agentsModel";
import "./agents.css";

export const AGENTS_OLD_RUNNER = "Agents: update kb-term on the host to see what they do.";

export interface AgentsLineProps extends Omit<AgentsWhere, "skin"> {
  agents: TermAgents;
  working: boolean;
  /** How many background agents the harness reported: only then an old runner is worth a word. */
  background: number;
  /** In the Now tab the list lies outside a Conversation view. */
  outside?: boolean;
}

/** What the line says now; null = there is no line. */
export function agentsLineParts(agents: TermAgents, nowMs: number): LinePart[] | null {
  if (agents.answer === null) return null;
  const parts = lineParts(agents.answer, clockOf(agents.answer.as_of_unix, agents.receivedAt, nowMs));
  return parts.length > 0 ? parts : null;
}

export function AgentsLine(p: AgentsLineProps): ReactElement | null {
  const [open, setOpen] = useState(false);
  const [opened, setOpened] = useState<OpenAgent | null>(null);
  const [order] = useState(() => new AgentOrder());
  const nowMs = useNowTick(30_000);
  const listId = useId();
  const parts = agentsLineParts(p.agents, nowMs);
  const { termId, sid, phone, linkCtx, harness, cards, reader } = p;
  const skin = phone || p.outside === true;
  const where = useMemo<AgentsWhere>(
    () => ({ termId, sid, phone, skin, linkCtx, harness, cards, reader }),
    [termId, sid, phone, skin, linkCtx, harness, cards, reader],
  );

  if (parts === null && !open) {
    return p.agents.tooOld && p.background > 0 ? (
      <p className="kb-agents kb-agents__old" data-testid="agents-old-runner">
        {AGENTS_OLD_RUNNER}
      </p>
    ) : null;
  }

  const close = (): void => {
    setOpen(false);
    setOpened(null);
  };
  // Esc folds the list; the next one is the view's own. Only for a keyboard that is in here: a click leaves it in the
  // terminal, as everywhere in the view, and an Esc there is the terminal's.
  const onKeyDown = (e: KeyboardEvent): void => {
    if (e.key !== "Escape" || !open || phone) return;
    e.preventDefault();
    e.stopPropagation();
    close();
  };
  const said = parts ?? [];
  return (
    <div className="kb-agents" data-testid="agents" role="group" aria-label="Agents" {...(phone ? { "data-phone": "" } : {})} {...(open ? { "data-open": "" } : {})} onKeyDown={onKeyDown}>
      <button
        type="button"
        className="kb-agents__head"
        data-testid="agents-line"
        {...(phone ? { "aria-haspopup": "dialog" as const } : { "aria-controls": open ? listId : undefined })}
        aria-expanded={open}
        aria-label={`Agents: ${said.length > 0 ? said.map((x) => x.text).join(", ") : "none running"}`}
        onMouseDown={keepFocus}
        onClick={() => (open ? close() : setOpen(true))}
      >
        <ConvIcon name="chevron" phone={phone} />
        <span className="kb-agents__title">Agents</span>
        <span className="kb-agents__parts">
          {said.map((x, i) => (
            <span key={x.id} className="kb-agents__part" data-part={x.id}>
              {i > 0 ? " · " : ""}
              {phone ? x.short : x.text}
            </span>
          ))}
        </span>
      </button>
      {open && !phone ? (
        <div className="kb-agents__panel" id={listId}>
          <AgentsList where={where} working={p.working} order={order} opened={opened} onOpen={setOpened} />
        </div>
      ) : null}
      {open && phone ? (
        <AgentsSheets where={where} working={p.working} order={order} agents={p.agents} opened={opened} onOpen={setOpened} onClose={close} />
      ) : null}
    </div>
  );
}

const stop = (e: SyntheticEvent): void => e.stopPropagation();

interface SheetsProps {
  where: AgentsWhere;
  working: boolean;
  order: AgentOrder;
  agents: TermAgents;
  opened: OpenAgent | null;
  onOpen(next: OpenAgent | null): void;
  onClose(): void;
}

/**
 * The phone's list and, over it, one agent. They go to the end of the page, but React still hands their events to
 * the view around them, where a tap gives the keyboard to the terminal: they stop here.
 */
function AgentsSheets({ where, working, order, agents, opened, onOpen, onClose }: SheetsProps): ReactElement {
  const [detent, setDetent] = useState<Detent>("full");
  const back = (): void => onOpen(null);
  return (
    <FullscreenPortal>
      <div
        className="kb-agents__layer"
        onKeyDown={stop}
        onPaste={stop}
        onPointerDown={stop}
        onMouseDown={stop}
        onMouseUp={stop}
        onClick={stop}
        onTouchStart={stop}
        onTouchMove={stop}
        onTouchEnd={stop}
      >
        <Sheet open slim peek="45dvh" full="80dvh" detent={detent} onDetentChange={setDetent} onClose={onClose} title="Agents" titleHidden id="kb-agents-sheet">
          <div className="kb-agents kb-agents__sheet" data-phone="" data-testid="agents-sheet">
            <div className="kb-agents__sheethead">
              <span className="kb-agents__title">Agents</span>
              <IconBtn className="kb-agents__iconbtn" label="Close agents" testId="agents-close" icon={<Icon.X width={20} height={20} aria-hidden="true" />} onClick={onClose} />
            </div>
            <AgentsList where={where} working={working} order={order} opened={opened} onOpen={onOpen} />
          </div>
        </Sheet>
        {opened !== null ? <AgentPage key={opened.key} where={where} order={order} agents={agents} opened={opened} onBack={back} /> : null}
      </div>
    </FullscreenPortal>
  );
}

function AgentPage({ where, order, agents, opened, onBack }: { where: AgentsWhere; order: AgentOrder; agents: TermAgents; opened: OpenAgent; onBack(): void }): ReactElement {
  const nowMs = useNowTick(5_000);
  const { answer, receivedAt } = agents;
  // The list has no agents for a run that a newer one followed: they are read for that run then.
  const omitted = answer?.runs.some((r) => r.id === opened.run && r.agents_omitted) === true;
  const older = useTermAgentRun(where.termId, where.sid, opened.run ?? "", omitted).answer;
  const found = (answer && findAgent(order, answer, opened.key)) ?? (older && findAgent(order, older, opened.key));
  // Until it is found again an agent is shown as it was last seen.
  const seen = useRef(opened.row);
  if (found !== null) seen.current = found;
  const row = seen.current;
  const { agent } = row;
  const asOf = answer?.as_of_unix ?? 0;
  const f = agentFacts(agent, asOf, clockOf(asOf, receivedAt, nowMs));
  const line = [...(agent.model !== undefined ? [shortModel(agent.model)] : []), f.doing, ...(f.age !== "" ? [f.age] : [])].join(" · ");
  return (
    <Sheet
      open
      slim
      peek="100dvh"
      full="100dvh"
      detent="peek"
      // One height: a drag down goes back to the list.
      onDetentChange={(d) => {
        if (d === "closed") onBack();
      }}
      onClose={onBack}
      title={agent.label}
      titleHidden
      id="kb-agent-sheet"
    >
      <div className="kb-agents kb-agents__page" data-phone="" data-testid="agent-page" data-state={agent.state}>
        <div className="kb-agents__sheethead">
          <IconBtn className="kb-agents__iconbtn" label="Back to the agents" testId="agent-back" icon={<Icon.ArrowLeft width={20} height={20} aria-hidden="true" />} onClick={onBack} />
          <span className="kb-agents__pagename">
            <span className="kb-agents__title">{agent.label}</span>
            <span className="kb-agents__dim" data-testid="agent-page-facts">
              {line}
            </span>
            <span className="kb-agents__dim">{f.figures.join(" · ")}</span>
          </span>
        </div>
        <AgentDetail where={where} row={row} />
      </div>
    </Sheet>
  );
}
