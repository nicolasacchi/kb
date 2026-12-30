// AGENTLARGE - on the phone an agent that is opened large fills the screen: a page over the panels, with the address
// that names the agent. So Back closes it, and a reload shows it again, also with no panels under it. Under it the
// Agents tab has the same agent, the one the reader went on to.

import { useContext, useEffect, useState, type ReactElement } from "react";
import { useTermRail } from "../rail/context";
import { foundText } from "./AgentLarge";
import { AgentLargeContext, useLargeAgent, type AgentLargeValue, type AgentRef } from "./agentLarge";
import { AgentLayer, AgentSheet } from "./AgentSheet";
import { AgentSides, type AgentSide } from "./AgentSides";
import { openInTab, useAgentsTab } from "./agentsTab";
import { useAgentsWhere } from "./useAgentsWhere";
import { useOneAgent } from "./useOneAgent";

export function AgentLargePage({ termId }: { termId: string }): ReactElement | null {
  const large = useContext(AgentLargeContext);
  const open = useLargeAgent(termId);
  const { sid, presumed, harness } = useTermRail();
  if (large === null || open === null) return null;
  const verified = presumed === true ? undefined : sid || undefined;
  return <Page key={verified ?? ""} a={open} sid={verified} harness={harness} large={large} />;
}

function Page({ a, sid, harness, large }: { a: AgentRef; sid: string | undefined; harness: string; large: AgentLargeValue }): ReactElement {
  const { onPasted } = useTermRail();
  const [side, setSide] = useState<AgentSide>("glance");
  const one = useOneAgent(a, sid);
  const { row, group } = one;
  const { termId } = a;
  // Back from the page finds the agent the reader went on to. A tab that has its list keeps it.
  const under = useAgentsTab(termId, sid ?? "").agent;
  const key = row?.key;
  useEffect(() => {
    if (sid === undefined || key === undefined || under === null || under.key === key) return;
    openInTab(termId, sid, { key, run: a.run, agent: a.agent });
  }, [termId, sid, key, under, a.run, a.agent]);
  const at = row === null ? -1 : group.findIndex((r) => r.key === row.key);
  const step = (dir: 1 | -1): void => {
    const to = at === -1 ? undefined : group[at + dir];
    if (to !== undefined) large.show({ termId, run: to.run, agent: to.agent.id }, null);
  };
  const where = useAgentsWhere(a.termId, sid, harness, true, row !== null);
  const says = foundText(one);
  return (
    <AgentLayer>
      <AgentSheet agent={row?.agent ?? null} place={at === -1 || group.length < 2 ? null : { at, of: group.length }} onStep={step} onBack={large.close}>
        {says !== null ? (
          <p className="kb-agents__note kb-agents__says" role="status" data-testid="agent-page-says">
            {says}
          </p>
        ) : null}
        {row !== null && where !== null ? (
          <AgentSides
            where={where}
            row={row}
            one={one}
            side={side}
            onSide={setSide}
            onAgent={(id) => large.show({ termId, run: row.run, agent: id }, null)}
            onQuoted={() => {
              // What covers the terminal goes: this page, then the panels under it.
              large.close();
              onPasted?.();
            }}
          />
        ) : null}
      </AgentSheet>
    </AgentLayer>
  );
}
