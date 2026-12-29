// AGENTLARGE - on the phone an agent fills the screen anyway: the page over the list, with the address that names the
// agent. So Back closes it, and a reload shows it again, also with no list under it.

import { useContext, type ReactElement } from "react";
import { useTermRail } from "../rail/context";
import { foundText } from "./AgentLarge";
import { AgentLargeContext, useLargeAgent, type AgentRef } from "./agentLarge";
import { AgentDetail } from "./AgentsList";
import { AgentLayer, AgentSheet } from "./AgentSheet";
import { useAgentsWhere } from "./useAgentsWhere";
import { useOneAgent } from "./useOneAgent";

export function AgentLargePage({ termId }: { termId: string }): ReactElement | null {
  const large = useContext(AgentLargeContext);
  const open = useLargeAgent(termId);
  const { sid, presumed, harness } = useTermRail();
  if (large === null || open === null) return null;
  const verified = presumed === true ? undefined : sid || undefined;
  return <Page key={verified ?? ""} a={open} sid={verified} harness={harness} onBack={large.close} />;
}

function Page({ a, sid, harness, onBack }: { a: AgentRef; sid: string | undefined; harness: string; onBack(): void }): ReactElement {
  const one = useOneAgent(a, sid);
  const { row } = one;
  const where = useAgentsWhere(a.termId, sid, harness, true, row !== null);
  const says = foundText(one);
  return (
    <AgentLayer>
      <AgentSheet agent={row?.agent ?? null} asOf={one.asOf} now={one.now} onBack={onBack}>
        {says !== null ? (
          <p className="kb-agents__note kb-agents__says" role="status" data-testid="agent-page-says">
            {says}
          </p>
        ) : null}
        {row !== null && where !== null ? <AgentDetail where={where} row={row} /> : null}
      </AgentSheet>
    </AgentLayer>
  );
}
