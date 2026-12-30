// AGENTLARGE, AGENTVIEW - one agent by its name, looked up in the list of its terminal: the poll of the list itself, and
// for an older run the read of that run. Used by the Agents tab, the large view and the phone's page.

import { useRef } from "react";
import type { TermAgent } from "../../api/generated/TermAgent";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useNowTick } from "../../hooks/useNowTick";
import { useTermAgentRun, useTermAgents } from "../../hooks/useTermAgents";
import { isWorkingRow } from "../convview/convState";
import { isAgent, type AgentRef } from "./agentLarge";
import { clockOf, groupAgents, type AgentRow } from "./agentsModel";
import { agentsOrder } from "./agentsTab";

export interface OneAgent {
  /** As it is now, or as it was last seen; null while it was never seen. */
  row: AgentRow | null;
  /**
   *   listed      it is in the list.
   *   gone        the list was read and does not have it.
   *   unreadable  there is no list to look in.
   *   loading     not known yet.
   */
  found: "listed" | "gone" | "unreadable" | "loading";
  /** The agents of its run (or those the session started itself) that can be read, in the list's order. */
  group: readonly AgentRow[];
  asOf: number;
  now: number;
  /** The name of an agent of the list, for "started by". */
  labelOf(id: string): string;
}

/** `sid`: the terminal's verified session; absent while there is none. */
export function useOneAgent(a: AgentRef, sid: string | undefined): OneAgent {
  const { rows } = useLiveSessions();
  const working = isWorkingRow(rows.find((r) => r.session_id === sid));
  const { answer, failed, receivedAt } = useTermAgents(a.termId, sid, { working, list: true });
  const nowMs = useNowTick(5_000);
  // The order and the keys are the tab's: there and here an agent is the same row, under the same key.
  const order = agentsOrder(a.termId, sid ?? "");
  const seen = useRef<{ a: AgentRef; row: AgentRow } | null>(null);
  const listed = a.run === undefined ? undefined : answer?.runs.find((r) => r.id === a.run);
  // The list has no agents for a run that a newer one followed.
  const omitted = listed?.agents_omitted === true;
  const older = useTermAgentRun(a.termId, sid ?? "", a.run ?? "", sid !== undefined && omitted);
  const run = omitted ? older.answer?.runs.find((r) => r.id === a.run && !r.agents_omitted) : listed;

  let agents: readonly TermAgent[] = [];
  if (a.run === undefined) agents = answer?.direct ?? [];
  else if (run !== undefined) agents = run.agents;
  const group = groupAgents(order, a.run, run?.phases ?? [], agents)
    .flatMap((g) => [...g.rows, ...g.finished])
    .filter((r) => r.agent.readable);
  const agent = agents.find((x) => isAgent(x, a.run, a));
  if (agent !== undefined) seen.current = { a, row: { key: order.key(a.run, agent), run: a.run, agent } };
  else if (seen.current !== null && (seen.current.a.run !== a.run || seen.current.a.agent !== a.agent)) seen.current = null;

  let found: OneAgent["found"] = "loading";
  if (agent !== undefined) found = "listed";
  else if (answer === null) found = sid === undefined || failed === true || receivedAt > 0 ? "unreadable" : "loading";
  else if (!omitted || older.answer !== null) found = "gone";
  else if (older.failed) found = "unreadable";
  // The figures of an agent that was seen go on counting from the last list there was.
  const last = useRef({ asOf: 0, receivedAt: 0 });
  if (answer !== null) last.current = { asOf: answer.as_of_unix, receivedAt };
  const { asOf } = last.current;
  const all = [...agents, ...(answer?.direct ?? [])];
  const labelOf = (id: string): string => all.find((x) => x.id === id || x.earlier_ids.includes(id))?.label ?? "another agent";
  return { row: seen.current?.row ?? null, found, group, asOf, now: clockOf(asOf, last.current.receivedAt, nowMs), labelOf };
}
