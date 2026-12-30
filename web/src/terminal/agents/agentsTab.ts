// AGENTVIEW - what the Agents tab of each terminal shows: the agent that is open in it, the lines that are opened out,
// and a workflow the page asked for ("See its agents"). The tab goes away when another one is selected and the phone's
// panels close with every use; what the person had open in it is here when it comes back.
//
// In memory only, one entry per terminal: ids and booleans, nothing an agent said. Another session clears it.

import { useSyncExternalStore } from "react";
import { AgentOrder } from "./agentsModel";

/** An agent open in the tab. */
export interface TabAgent {
  /** Its lasting key in the list (`AgentOrder`): the row that gets the keyboard back. */
  key: string;
  run: string | undefined;
  agent: string;
}

/** A workflow to bring into view. `n` tells two requests for the same one apart. */
export interface ShowRun {
  run: string;
  n: number;
}

export interface AgentsTabState {
  agent: TabAgent | null;
  /** Opened or closed by the person; a line that is not in it is as the list has it. */
  folds: ReadonlyMap<string, boolean>;
  show: ShowRun | null;
  /** The places of the rows, so the list is in the same order when it comes back. */
  order: AgentOrder;
}

const tabs = new Map<string, AgentsTabState>();
const listeners = new Set<() => void>();
let shows = 0;

const fresh = (): AgentsTabState => ({ agent: null, folds: new Map(), show: null, order: new AgentOrder() });

const slotOf = (termId: string, sid: string): string => `${termId}\n${sid}`;

/**
 * The entry of a terminal's session, made when it is first asked for. A read takes nothing from another session: two
 * parts of the page can name different ones for a moment (a binding that is being read again), and each must find the
 * same object at every read.
 */
function entry(termId: string, sid: string): AgentsTabState {
  const slot = slotOf(termId, sid);
  const at = tabs.get(slot);
  if (at !== undefined) return at;
  const next = fresh();
  tabs.set(slot, next);
  return next;
}

function write(termId: string, sid: string, over: Partial<AgentsTabState>): void {
  const slot = slotOf(termId, sid);
  const next = { ...entry(termId, sid), ...over };
  // The person goes on in this session: what was open in the one before is of no use.
  for (const other of [...tabs.keys()]) if (other !== slot && other.startsWith(slotOf(termId, ""))) tabs.delete(other);
  tabs.set(slot, next);
  for (const l of listeners) l();
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** `sid`: the terminal's verified session. */
export function useAgentsTab(termId: string, sid: string): AgentsTabState {
  const read = (): AgentsTabState => entry(termId, sid);
  return useSyncExternalStore(subscribe, read, read);
}

/** The order the rows of a terminal have, for a view that has the same agents. */
export const agentsOrder = (termId: string, sid: string): AgentOrder => entry(termId, sid).order;

export const openInTab = (termId: string, sid: string, agent: TabAgent | null): void => write(termId, sid, { agent });

export function setFold(termId: string, sid: string, id: string, open: boolean): void {
  write(termId, sid, { folds: new Map(entry(termId, sid).folds).set(id, open) });
}

export const EARLIER_FOLD = "earlier";
export const runFold = (run: string): string => `run:${run}`;

/** Show this workflow in the list: an agent that is open goes back to it, and an older workflow is opened out. */
export function showRunInTab(termId: string, sid: string, run: string): void {
  shows += 1;
  const folds = new Map(entry(termId, sid).folds).set(EARLIER_FOLD, true).set(runFold(run), true);
  write(termId, sid, { agent: null, folds, show: { run, n: shows } });
}

/** The list has it in view. */
export function shownInTab(termId: string, sid: string, n: number): void {
  if (entry(termId, sid).show?.n === n) write(termId, sid, { show: null });
}

/** Test seam: nothing is open anywhere. */
export function resetAgentsTab(): void {
  tabs.clear();
  for (const l of listeners) l();
}
