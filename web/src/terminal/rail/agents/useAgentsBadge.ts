// AGENTVIEW - the count on the Agents tab: how many agents run now. Not a call for the person, so it is told as
// "3 running" and in the working tone. The number is the daemon's own; the same poll and key as the one line on the
// page has (10 s; 3 s while the tab is on screen), and for a verified session only.

import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useTermAgents } from "../../../hooks/useTermAgents";
import { isWorkingRow } from "../../convview/convState";
import { useTermRail } from "../context";

export function useAgentsBadge(): number | undefined {
  const { termId, sid, presumed } = useTermRail();
  const verified = presumed ? undefined : sid || undefined;
  const { rows } = useLiveSessions();
  const row = verified === undefined ? undefined : rows.find((r) => r.session_id === verified);
  const { answer } = useTermAgents(termId, verified, { working: isWorkingRow(row), background: row?.background?.agent ?? 0 });
  return answer !== null && answer.open > 0 ? answer.open : undefined;
}
