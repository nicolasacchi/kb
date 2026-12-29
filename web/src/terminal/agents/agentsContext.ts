// AGENTSUI - the agents of the session a Conversation view shows, for the parts of the view that speak of them: the
// line above the message field, the Subagents strip and the line of a workflow in the turn list. One poll feeds them
// (`AgentsFeed`); a context, so a poll draws these parts again and not the conversation. Null = there is no feed.

import { createContext, useContext } from "react";
import { NO_AGENTS, type TermAgents } from "../../hooks/useTermAgents";

export interface AgentsFeedValue {
  termId: string;
  sid: string;
  working: boolean;
  agents: TermAgents;
}

export const AgentsFeedContext = createContext<AgentsFeedValue | null>(null);

export function useAgentsFeed(): TermAgents {
  return useContext(AgentsFeedContext)?.agents ?? NO_AGENTS;
}
