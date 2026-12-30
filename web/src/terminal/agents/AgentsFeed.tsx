// AGENTSUI - the poll of a Conversation view's agents, around the view: the view itself does not render for it, only
// what reads the context does.

import { useMemo, type ReactElement, type ReactNode } from "react";
import { useTermAgents } from "../../hooks/useTermAgents";
import { AgentsFeedContext, type AgentsFeedValue } from "./agentsContext";

export interface AgentsFeedProps {
  termId: string;
  sid: string;
  /** The binding is a guess from the folder: the daemon answers for verified ones only, so nothing is asked. */
  presumed: boolean;
  working: boolean;
  /** How many background agents the harness reports. */
  background: number;
  children: ReactNode;
}

export function AgentsFeed({ termId, sid, presumed, working, background, children }: AgentsFeedProps): ReactElement {
  const { answer, tooOld, receivedAt } = useTermAgents(termId, presumed ? undefined : sid, { working, background });
  const value = useMemo<AgentsFeedValue>(
    () => ({ termId, sid, working, agents: { answer, tooOld, receivedAt } }),
    [termId, sid, working, answer, tooOld, receivedAt],
  );
  return <AgentsFeedContext.Provider value={value}>{children}</AgentsFeedContext.Provider>;
}
