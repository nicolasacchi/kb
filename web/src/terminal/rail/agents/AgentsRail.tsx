// AGENTVIEW - the Agents tab of the terminal's right panel: the agents of the session, and one of them at a time in
// the place of the list. The same for Claude Code and omp, on a computer and in the phone's panels sheet.
//
// What is open in it is remembered while the terminal's session is the same (`agents/agentsTab.ts`). While an agent is
// open larger in the main area the tab has the list, with that agent marked: one agent is never on the page twice.
// Back and Esc go one step: the large view, then the agent here, then the panels. With no list the tab says why, in
// one sentence, and has what the last save knows.

import { useContext, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { TermAgentsReason } from "../../../api/generated/TermAgentsReason";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useTermAgents, type TermAgents } from "../../../hooks/useTermAgents";
import { AgentGlance } from "../../agents/AgentGlance";
import { foundText } from "../../agents/AgentLarge";
import { AgentLargeContext, useLargeAgent, type AgentLargeValue } from "../../agents/agentLarge";
import { AgentsList } from "../../agents/AgentsList";
import { AGENTS_OLD_RUNNER } from "../../agents/AgentsLine";
import { agentsOrder, openInTab, useAgentsTab, type TabAgent } from "../../agents/agentsTab";
import { LastSave } from "../../agents/LastSave";
import { useAgentsWhere } from "../../agents/useAgentsWhere";
import { useOneAgent } from "../../agents/useOneAgent";
import { isWorkingRow } from "../../convview/convState";
import { opensHere } from "../../hub/railModel";
import { useTermLayer } from "../../phone/useSheetHistory";
import { useTermRail } from "../context";
import "../../agents/agents.css";

export const AGENTS_NOT_LINKED = "This terminal is not linked to a session yet.";
export const AGENTS_PRESUMED = "Which session runs here is only a guess, so its agents are not shown.";
export const AGENTS_NOT_READ = "The agents cannot be read now.";
const REASONS: Record<TermAgentsReason, string> = {
  unbound: AGENTS_NOT_LINKED,
  "unsupported-harness": "The agents of this program cannot be listed.",
  "not-found": "The log of this session was not found yet.",
  "runner-too-old": AGENTS_OLD_RUNNER,
  unavailable: AGENTS_NOT_READ,
};

/** Why there is no list; null while that is not known yet. */
function whyNoList(a: TermAgents): string | null {
  if (a.reason !== undefined) return REASONS[a.reason];
  return a.failed === true || a.receivedAt > 0 ? AGENTS_NOT_READ : null;
}

export function AgentsRail(): ReactElement {
  const { termId, harness, sid, presumed } = useTermRail();
  const phone = usePhonePanel();
  // The daemon answers for a verified session only.
  if (sid && presumed !== true) return <Tab key={`${termId} ${sid}`} termId={termId} sid={sid} harness={harness} phone={phone} />;
  return <NoList text={sid ? AGENTS_PRESUMED : AGENTS_NOT_LINKED} sid={sid || undefined} harness={harness} phone={phone} />;
}

function NoList({ text, sid, harness, phone }: { text: string; sid: string | undefined; harness: string; phone: boolean }): ReactElement {
  const { termId } = useTermRail();
  return (
    <div className="kb-agents kb-agentstab" data-testid="agents-tab" {...(phone ? { "data-phone": "" } : {})}>
      <p className="kb-agents__note" data-testid="agents-why">
        {text}
      </p>
      {sid !== undefined ? <LastSave termId={termId} sid={sid} harness={harness} phone={phone} /> : null}
    </div>
  );
}

/** What scrolls the tab: the panel, or the phone's sheet around it. */
function scrollerOf(el: Element | null): HTMLElement | null {
  for (let at = el?.parentElement ?? null; at !== null; at = at.parentElement) {
    if (at.scrollHeight > at.clientHeight && at.classList.length > 0 && /auto|scroll/.test(getComputedStyle(at).overflowY)) return at;
  }
  return null;
}

/** The keyboard goes along with what the tab shows, but never away from somebody who types elsewhere. */
function mayTakeFocus(root: HTMLElement): boolean {
  const at = document.activeElement;
  if (at === null || at === document.body || root.contains(at)) return true;
  return !(at instanceof HTMLInputElement || at instanceof HTMLTextAreaElement || (at instanceof HTMLElement && at.isContentEditable));
}

const rowButton = (root: HTMLElement, key: string): HTMLElement | null =>
  [...root.querySelectorAll<HTMLElement>("[data-key]")].find((b) => b.dataset.key === key) ?? null;

interface TabProps {
  termId: string;
  sid: string;
  harness: string;
  phone: boolean;
}

function Tab({ termId, sid, harness, phone }: TabProps): ReactElement {
  const { rows } = useLiveSessions();
  const row = rows.find((r) => r.session_id === sid);
  const agents = useTermAgents(termId, sid, { working: isWorkingRow(row), list: true, background: row?.background?.agent ?? 0 });
  const tab = useAgentsTab(termId, sid);
  const page = useContext(AgentLargeContext);
  const large = page?.shows(termId) === true ? page : null;
  const shown = useLargeAgent(termId);
  const root = useRef<HTMLDivElement>(null);
  /** Where the list stood when an agent was opened from it. */
  const place = useRef(0);
  // On the phone the agent stays here under its page; on a computer the list stands beside it.
  const open = shown !== null && !phone ? null : tab.agent;

  const show = (next: TabAgent, from: HTMLElement): void => {
    if (!phone && shown !== null) return large?.show({ termId, run: next.run, agent: next.agent }, from);
    if (tab.agent === null) place.current = scrollerOf(root.current)?.scrollTop ?? 0;
    openInTab(termId, sid, next);
  };
  const back = (): void => openInTab(termId, sid, null);

  // Back closes the agent before the panels. The panels' own layer is made after what is in them, so this one waits
  // for the next draw: the layer that was made last closes first.
  const [armed, setArmed] = useState(false);
  useEffect(() => setArmed(true), []);
  useTermLayer(phone && armed && open !== null, back);

  const was = useRef(open);
  useLayoutEffect(() => {
    const before = was.current;
    was.current = open;
    const el = root.current;
    if (before === open || el === null) return;
    const scroller = scrollerOf(el);
    if (scroller !== null) scroller.scrollTop = open === null ? place.current : 0;
    // The large view has the keyboard, and gives it back itself.
    if (shown !== null || !mayTakeFocus(el)) return;
    if (open !== null) el.querySelector<HTMLElement>("[data-back]")?.focus({ preventScroll: true });
    else (before === null ? null : rowButton(el, before.key) ?? el)?.focus();
  }, [open, shown]);

  // Beside the large view stands the list, and it is still there when that closes.
  const twice = !phone && shown !== null && tab.agent !== null;
  useEffect(() => {
    if (twice) openInTab(termId, sid, null);
  }, [twice, termId, sid]);

  // Opened larger from here, the button that did it is gone: the keyboard comes back to the row. With no button (the
  // address did it) the terminal gets it.
  useEffect(() => {
    if (large === null || shown === null || phone || large.opener.current === null || large.opener.current.isConnected) return;
    large.opener.current = root.current?.querySelector<HTMLElement>("[data-larger] button") ?? null;
  });

  const onKeyDown = (e: KeyboardEvent): void => {
    if (e.key !== "Escape" || e.defaultPrevented || open === null) return;
    e.preventDefault();
    e.stopPropagation();
    if (!e.repeat) back();
  };

  if (agents.answer === null) {
    const why = whyNoList(agents);
    if (why !== null) return <NoList text={why} sid={sid} harness={harness} phone={phone} />;
  }
  return (
    <div ref={root} className="kb-agents kb-agentstab" data-testid="agents-tab" tabIndex={-1} onKeyDown={onKeyDown} {...(phone ? { "data-phone": "" } : {})}>
      {agents.answer === null ? (
        <p className="kb-agents__note">Loading agents</p>
      ) : open !== null ? (
        <Agent key={open.key} open={open} termId={termId} sid={sid} harness={harness} phone={phone} large={large} onBack={back} />
      ) : (
        <AgentsList termId={termId} sid={sid} phone={phone} agents={agents} answer={agents.answer} shown={phone ? null : shown} onOpen={show} />
      )}
    </div>
  );
}

function Agent({ open, termId, sid, harness, phone, large, onBack }: TabProps & { open: TabAgent; large: AgentLargeValue | null; onBack(): void }): ReactElement {
  const { onPasted } = useTermRail();
  const ref = { termId, run: open.run, agent: open.agent };
  const one = useOneAgent(ref, sid);
  const { row } = one;
  const where = useAgentsWhere(termId, sid, harness, phone, true);
  const says = foundText(one);
  const agent = row?.agent.id ?? open.agent;
  return (
    <>
      <div className="kb-agentstab__bar">
        <button type="button" className="kb-agentstab__back" data-back="" data-testid="agents-back" onClick={onBack}>
          <Icon.ArrowLeft width={14} height={14} aria-hidden="true" focusable={false} />
          All agents
        </button>
        {large !== null && row?.agent.readable === true ? (
          // A link, so that it can be opened in a new tab.
          <Link
            className="kb-agentstab__large"
            data-testid="agent-larger"
            to={large.href({ ...ref, agent })}
            onClick={(e) => {
              if (!opensHere(e) || e.altKey) return;
              e.preventDefault();
              large.show({ ...ref, agent }, e.currentTarget);
            }}
          >
            Open large
          </Link>
        ) : null}
      </div>
      {says !== null ? (
        <p className="kb-agents__note" role="status" data-testid="agent-says">
          {says}
        </p>
      ) : null}
      {row !== null && where !== null ? (
        <AgentGlance
          where={where}
          row={row}
          asOf={one.asOf}
          now={one.now}
          labelOf={one.labelOf}
          elsewhere={large !== null ? "Open large shows all it said and did." : ""}
          onAgent={(id) => openInTab(termId, sid, { key: agentsOrder(termId, sid).key(open.run, { id, earlier_ids: [] }), run: open.run, agent: id })}
          onQuoted={onPasted}
        />
      ) : null}
    </>
  );
}
