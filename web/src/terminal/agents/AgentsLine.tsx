// AGENTSUI, AGENTVIEW - the one line that says what the session's agents do ("Agents: 3 running \u00b7 7 finished"). It is
// a button that opens the Agents tab, where the agents are; there is no list anywhere else on the page.
//
// Two places have it: above the message field of the Conversation view, while an agent runs and for ten minutes after
// the last one ended, and the Now tab, as long as the session has agents. Outside a terminal page there is no tab to
// open: it is then plain text.

import { useContext, type ReactElement, type MouseEvent } from "react";
import { Icon } from "@kb/ui/icons";
import { useNowTick } from "../../hooks/useNowTick";
import type { TermAgents } from "../../hooks/useTermAgents";
import { TermRailContext } from "../rail/context";
import { allParts, clockOf, lineParts, type LinePart } from "./agentsModel";
import "./agents.css";

export const AGENTS_OLD_RUNNER = "Agents: update kb-term on the host to see what they do.";

export interface AgentsLineProps {
  agents: TermAgents;
  phone: boolean;
  /** How many background agents the harness reported: only then an old runner is worth a word. */
  background: number;
  /** Also for agents that ended long ago (the Now tab). */
  always?: boolean;
  /** How many agents the last save has, for a line without a live list. */
  saved?: number;
  /** Keep the keyboard where it is on a press: in the Conversation view the terminal has it. */
  onMouseDown?(e: MouseEvent): void;
}

/** What the line says; null = there is no line. */
export function agentsLineParts(agents: TermAgents, nowMs: number, always = false): LinePart[] | null {
  if (agents.answer === null) return null;
  const now = lineParts(agents.answer, clockOf(agents.answer.as_of_unix, agents.receivedAt, nowMs));
  const parts = now.length === 0 && always ? allParts(agents.answer) : now;
  return parts.length > 0 ? parts : null;
}

export function AgentsLine({ agents, phone, background, always = false, saved = 0, onMouseDown }: AgentsLineProps): ReactElement | null {
  const nowMs = useNowTick(30_000);
  const { openTab } = useContext(TermRailContext);
  const parts = agentsLineParts(agents, nowMs, always);
  if (parts === null && agents.tooOld && background > 0) {
    return (
      <p className="kb-agents kb-agents__old" data-testid="agents-old-runner">
        {AGENTS_OLD_RUNNER}
      </p>
    );
  }
  if (parts === null && saved === 0) return null;
  const words = (
    <span className="kb-agents__parts">
      {"Agents: "}
      {parts === null
        ? `${saved} in the last save`
        : parts.map((x, i) => (
            <span key={x.id} className="kb-agents__part" data-part={x.id}>
              {i > 0 ? " \u00b7 " : ""}
              {x.text}
            </span>
          ))}
    </span>
  );
  return (
    <div className="kb-agents kb-agents--line" data-testid="agents" {...(phone ? { "data-phone": "" } : {})}>
      {openTab === undefined ? (
        <p className="kb-agents__head" data-testid="agents-line">
          {words}
        </p>
      ) : (
        <button type="button" className="kb-agents__head" data-testid="agents-line" title="Show the agents" onMouseDown={onMouseDown} onClick={(e) => openTab("agents", e.currentTarget)}>
          {words}
          <Icon.Arrow width={14} height={14} aria-hidden="true" focusable={false} />
        </button>
      )}
    </div>
  );
}
