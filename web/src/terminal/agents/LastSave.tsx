// AGENTVIEW - the agents a session had at its last save, in the Agents tab while there is no live list: a session that
// is not verified, a runner that is too old, a log that is not there. They are counts and turns of the capture, not of
// now. With the list on screen this is not shown: an agent has one row.

import type { ReactElement } from "react";
import { useConvSubagents } from "../../hooks/useConvSubagents";
import { ConvPhoneContext } from "../convview/ConvIcon";
import { ConvSubagents } from "../convview/ConvSubagents";
import { ConvWorkflowRuns } from "../convview/ConvWorkflowRuns";
import { useConvLinkCtx } from "../convview/useConvLinkCtx";
import "../convview/convview.css";
import "../convview/convphone.css";
import "./agents.css";

export function LastSave({ termId, sid, harness, phone }: { termId: string; sid: string; harness: string; phone: boolean }): ReactElement | null {
  const { cards, reader, workflows } = useConvSubagents(sid, true);
  const linkCtx = useConvLinkCtx(termId, sid, true);
  if (cards.length === 0 && workflows === undefined) return null;
  return (
    <section className="kb-agents__saved" data-testid="agents-last-save" aria-label="From the last save">
      <h3 className="kb-agents__h">From the last save</h3>
      <div className="kb-convview kb-agents__savedlist" {...(phone ? { "data-phone": "" } : {})}>
        <ConvPhoneContext.Provider value={phone}>
          <ConvSubagents cards={cards} reader={reader} sessionId={sid} linkCtx={linkCtx} harness={harness} />
          <ConvWorkflowRuns workflows={workflows} />
        </ConvPhoneContext.Provider>
      </div>
    </section>
  );
}
