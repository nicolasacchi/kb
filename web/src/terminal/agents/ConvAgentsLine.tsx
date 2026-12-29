// AGENTSUI - the Agents line of a Conversation view, fed by the view's own poll.

import { useContext, type ReactElement } from "react";
import { AgentsFeedContext } from "./agentsContext";
import { AgentsLine, type AgentsLineProps } from "./AgentsLine";

export type ConvAgentsLineProps = Omit<AgentsLineProps, "termId" | "sid" | "working" | "agents" | "outside">;

export function ConvAgentsLine(props: ConvAgentsLineProps): ReactElement | null {
  const feed = useContext(AgentsFeedContext);
  if (feed === null) return null;
  // Another session, another list: nothing that was open is carried over.
  return <AgentsLine key={`${feed.termId} ${feed.sid}`} {...props} termId={feed.termId} sid={feed.sid} working={feed.working} agents={feed.agents} />;
}
