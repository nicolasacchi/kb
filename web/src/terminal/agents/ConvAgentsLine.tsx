// AGENTSUI - the Agents line of a Conversation view, fed by the view's own poll.

import { useContext, type ReactElement } from "react";
import { keepFocus } from "../convview/ConvText";
import { AgentsFeedContext } from "./agentsContext";
import { AgentsLine } from "./AgentsLine";

export function ConvAgentsLine({ phone, background }: { phone: boolean; background: number }): ReactElement | null {
  const feed = useContext(AgentsFeedContext);
  return feed === null ? null : <AgentsLine agents={feed.agents} phone={phone} background={background} onMouseDown={keepFocus} />;
}
