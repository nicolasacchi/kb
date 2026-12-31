// AGENTLARGE - what an agent that fills the pane or the screen has beside its turns: the links of its text and its
// captured transcript, as under its row in the Conversation view. That view may not be there (the Now tab, a reload),
// so they are read here, from the same cache entries.

import { useMemo } from "react";
import { useConvSubagents } from "../../hooks/useConvSubagents";
import { useConvLinkCtx } from "../convview/useConvLinkCtx";
import type { AgentsWhere } from "./AgentsList";

/** `on`: the agent is known. Null without a verified session. */
export function useAgentsWhere(termId: string, sid: string | undefined, harness: string, phone: boolean, on: boolean): AgentsWhere | null {
  const linkCtx = useConvLinkCtx(termId, sid, on);
  const { cards, reader } = useConvSubagents(sid, on);
  return useMemo(
    () => (sid === undefined ? null : { termId, sid, phone, skin: true, harness, linkCtx, cards, reader }),
    [termId, sid, phone, harness, linkCtx, cards, reader],
  );
}
