// AGENTSUI, AGENTVIEW - what the Agents tab and the one line elsewhere say of an answer of
// `GET /api/terms/{id}/agents`. Pure: no React, no clock of its own. The age of an open call is counted from
// `as_of_unix`, when the daemon read the files; the time since a start goes on between two answers, so its caller
// passes `nowUnix` on the same clock (`clockOf`).
//
// Only what the files say is said. A figure that is not known is absent from the answer and is left out here: it is
// never 0. "no news for 5 min" is a figure and no state. A long command writes nothing, so an open call is never
// called quiet: it says how long it runs.

import type { TermAgent } from "../../api/generated/TermAgent";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import type { TermAgentsAnswer } from "../../api/generated/TermAgentsAnswer";
import type { TermAgentState } from "../../api/generated/TermAgentState";

/** The line stays this long after the last agent ended. */
export const RECENT_SECS = 600;
/** An open agent with no call open is "no news" after this long without a write. */
export const QUIET_SECS = 60;
/** From here on "no news" is said in the warning tone. Still no state: nobody but the person can know. */
export const QUIET_WARN_SECS = 600;

/** The daemon's clock now: its last reading plus the time since. */
export function clockOf(asOfUnix: number, receivedAt: number, nowMs: number): number {
  return asOfUnix + Math.max(0, Math.floor((nowMs - receivedAt) / 1000));
}

/** "40 s", "2 min", "1 h 5 min", "3 days". */
export function span(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  if (h < 48) return m % 60 === 0 || h >= 10 ? `${h} h` : `${h} h ${m % 60} min`;
  return `${Math.floor(h / 24)} days`;
}

/** 310, "6.6k", "141k", "1.2M". */
export function tokens(n: number): string {
  if (n >= 999_500) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 9_950) return `${Math.round(n / 1000)}k`;
  if (n >= 1_000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}

const count = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"}`;

/** "claude-opus-5-6" -> "opus"; "maker/model-a" -> "model-a". */
export function shortModel(model: string): string {
  return /\b(opus|sonnet|haiku|fable)\b/i.exec(model)?.[1].toLowerCase() ?? model.slice(model.lastIndexOf("/") + 1);
}

/** The second try of an agent, in words; empty for a first one. */
export function tryText(tries: number): string {
  if (tries <= 1) return "";
  return tries === 2 ? "second try" : tries === 3 ? "third try" : `try ${tries}`;
}

// ----- one row -----

/** What a call of this tool does, by the names the harnesses give their tools (in any case). */
type Verb = readonly [now: string, past: string];
const VERBS: ReadonlyMap<string, Verb> = new Map<string, Verb>([
  ...["read", "notebookread"].map((t): [string, Verb] => [t, ["Reading", "read"]]),
  ...["edit", "write", "multiedit", "notebookedit", "ast_edit", "apply_patch"].map((t): [string, Verb] => [t, ["Changing", "changed"]]),
  ...["grep", "glob", "find", "search", "ast_grep"].map((t): [string, Verb] => [t, ["Searching", "searched"]]),
  ...["bash", "shell", "exec", "eval"].map((t): [string, Verb] => [t, ["Running:", "ran"]]),
]);

function callText(t: { name: string; target?: string }, at: 0 | 1): string {
  const verb = VERBS.get(t.name.toLowerCase());
  // With no target the tool's name says more than a verb alone.
  if (verb === undefined || !t.target) return `${at === 0 ? "Using" : "used"} ${t.name}`;
  return `${verb[at]} ${t.target}`;
}

/** The second line of a row: what the agent does, or how it ended. `tail` is never cut off by a long `text`. */
export interface RowLine {
  text: string;
  tail: string;
  /** It ended badly, or there is no news for long. */
  warn: boolean;
}

export function rowLine(a: TermAgent, asOfUnix: number): RowLine {
  switch (a.state) {
    case "finished":
      return { text: a.said || "Finished", tail: "", warn: false };
    case "failed": {
      const how = failedText(a.why);
      return { text: a.said ? `${how}: ${a.said}` : how, tail: "", warn: true };
    }
    case "stopped":
      return { text: "Stopped", tail: "", warn: false };
    case "no-end":
      return { text: "No end recorded", tail: "", warn: false };
    case "open":
      return openLine(a, asOfUnix);
  }
}

function openLine(a: TermAgent, asOfUnix: number): RowLine {
  const p = a.pending;
  if (p !== undefined) {
    const tail: string[] = [];
    if (p.count > 1) tail.push(`and ${p.count - 1} more`);
    if (p.since_unix !== undefined && asOfUnix - p.since_unix >= QUIET_SECS) tail.push(`for ${span(asOfUnix - p.since_unix)}`);
    return { text: callText(p, 0), tail: tail.join(" "), warn: false };
  }
  const quiet = a.last_write_unix === undefined ? 0 : asOfUnix - a.last_write_unix;
  const text = a.last_tool === undefined ? "Starting" : `Last: ${callText(a.last_tool, 1)}`;
  return { text, tail: quiet >= QUIET_SECS ? `\u00b7 no news for ${span(quiet)}` : "", warn: quiet >= QUIET_WARN_SECS };
}

export const failedText = (why: TermAgent["why"]): string => (why === "limit" ? "Stopped on a usage limit" : "Stopped on an error");

/** How long it took, in seconds; null when the log does not say. */
function tookSecs(a: Pick<TermAgent, "duration_ms" | "started_unix" | "ended_unix">): number | null {
  if (a.duration_ms !== undefined) return a.duration_ms / 1000;
  return a.started_unix !== undefined && a.ended_unix !== undefined ? a.ended_unix - a.started_unix : null;
}

/** The time at the right of a row: since its start while it runs, else how long it took. */
export function rowTime(a: TermAgent, nowUnix: number): string {
  if (a.state === "open") return a.started_unix === undefined ? "" : span(nowUnix - a.started_unix);
  const t = tookSecs(a);
  return t === null ? "" : span(t);
}

/** "Running for 9 min", "Finished, took 12 min", "Failed after 4 min": the head of one agent. */
export function agentStateText(a: TermAgent, nowUnix: number): string {
  const t = rowTime(a, nowUnix);
  switch (a.state) {
    case "open":
      return t === "" ? "Running" : `Running for ${t}`;
    case "finished":
      return t === "" ? "Finished" : `Finished, took ${t}`;
    case "failed":
      return t === "" ? "Failed" : `Failed after ${t}`;
    case "stopped":
      return t === "" ? "Stopped" : `Stopped after ${t}`;
    case "no-end":
      return "No end recorded";
  }
}

/** The quiet last line of one agent: what it is and what it used. Only what is known. */
export function agentQuiet(a: TermAgent, nowUnix: number): string[] {
  const out: string[] = [];
  // Every agent of a workflow has this one: it says nothing beside its name.
  if (a.agent_type !== undefined && a.agent_type !== "workflow-subagent") out.push(a.agent_type);
  if (a.model !== undefined) out.push(shortModel(a.model));
  const t = rowTime(a, nowUnix);
  if (t !== "") out.push(t);
  // Two different things: what it wrote, and the size of its context at the end. Never one for the other.
  if (a.output_tokens !== undefined) out.push(`${tokens(a.output_tokens)} tokens written`);
  else if (a.context_tokens !== undefined) out.push(`context ${tokens(a.context_tokens)} at the end`);
  return out;
}

const NAMELESS = "workflow";
export const runName = (r: Pick<TermAgentRun, "name">): string => r.name ?? NAMELESS;

/** How a run stands and for how long: "running, 14 min", "2 failed, 16 min". */
export function runText(r: TermAgentRun, nowUnix: number): string {
  const failed = r.counts?.failed ?? 0;
  let how = r.status === "completed" ? "finished" : endText(r);
  if ((r.status === "completed" || r.status === "failed") && failed > 0) how = `${failed} failed`;
  const secs = r.status === "open" ? (r.started_unix === undefined ? null : nowUnix - r.started_unix) : tookSecs(r);
  return secs === null ? how : `${how}, ${span(secs)}`;
}

function endText(r: Pick<TermAgentRun, "status">): string {
  switch (r.status) {
    case "open":
      return "running";
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "killed":
      return "stopped";
    case "ended":
      return "ended";
    case "no-end":
      return "no end recorded";
  }
}

/** How a workflow ended, for its line in the conversation: a completed one can hold agents that failed. */
export function runEndText(r: TermAgentRun): string {
  const c = r.counts;
  const parts = [endText(r)];
  if (c !== undefined) {
    if (c.failed > 0) parts.push(`${c.failed} failed`);
    if (c.stopped > 0) parts.push(`${c.stopped} stopped`);
    if (c.finished > 0) parts.push(`${c.finished} finished`);
  }
  return parts.join(" · ");
}

// ----- the line -----

export interface LinePart {
  id: "open" | "failed" | "finished" | "stopped";
  n: number;
  text: string;
}

const isRecent = (endUnix: number | undefined, nowUnix: number): boolean => endUnix !== undefined && nowUnix - endUnix < RECENT_SECS;

/** The run is open, or ended a short while ago. */
export function isCurrentRun(r: TermAgentRun, nowUnix: number): boolean {
  if (r.status === "open") return true;
  return r.status !== "no-end" && isRecent(r.ended_unix, nowUnix);
}

function countParts(open: number, runs: readonly TermAgentRun[], direct: readonly TermAgent[]): LinePart[] {
  let [finished, failed, stopped] = [0, 0, 0];
  const one = (state: TermAgentState): void => {
    if (state === "finished") finished += 1;
    else if (state === "stopped") stopped += 1;
    else if (state === "failed") failed += 1;
  };
  for (const r of runs) {
    if (!r.agents_omitted) for (const x of r.agents) one(x.state);
    else if (r.counts) {
      finished += r.counts.finished;
      failed += r.counts.failed;
      stopped += r.counts.stopped;
    }
  }
  for (const x of direct) one(x.state);
  const parts: LinePart[] = [
    { id: "open", n: open, text: `${open} running` },
    { id: "failed", n: failed, text: `${failed} failed` },
    { id: "finished", n: finished, text: `${finished} finished` },
    { id: "stopped", n: stopped, text: `${stopped} stopped` },
  ];
  return parts.filter((p) => p.n > 0);
}

/**
 * What the one line says, about what goes on now: open runs, runs and agents that ended a short while ago. Empty =
 * no line. The agents of an open run count until it ends, however long ago they finished. One that stopped on a usage
 * limit has failed: which of the two it was is said where the agent is.
 */
export function lineParts(a: TermAgentsAnswer, nowUnix: number): LinePart[] {
  return countParts(
    a.open,
    a.runs.filter((r) => isCurrentRun(r, nowUnix)),
    a.direct.filter((x) => isRecent(x.ended_unix, nowUnix)),
  );
}

/** The same for all agents the session had, for a place that keeps its line. */
export const allParts = (a: TermAgentsAnswer): LinePart[] => countParts(a.open, a.runs, a.direct);

// ----- the list -----

/** A name as it is compared: a captured agent and one of the list are the same by it. */
export const foldName = (s: string): string => s.trim().toLowerCase();

/**
 * One lasting key per agent and the place it was first seen at. An agent that is tried again comes back under a
 * new id with its old ones beside it: it keeps its key, so an opened row stays open and in its place.
 */
export class AgentOrder {
  private readonly keys = new Map<string, string>();
  private readonly places = new Map<string, number>();

  key(run: string | undefined, a: Pick<TermAgent, "id" | "earlier_ids">): string {
    const name = (id: string): string => `${run ?? ""}\n${id}`;
    const ids = [a.id, ...a.earlier_ids].map(name);
    const key = ids.map((i) => this.keys.get(i)).find((k) => k !== undefined) ?? ids[0];
    for (const i of ids) this.keys.set(i, key);
    if (!this.places.has(key)) this.places.set(key, this.places.size);
    return key;
  }

  place(key: string): number {
    return this.places.get(key) ?? this.places.size;
  }
}

const RANK: Record<TermAgentState, number> = { open: 0, failed: 1, stopped: 2, "no-end": 3, finished: 4 };

export interface AgentRow {
  key: string;
  run: string | undefined;
  agent: TermAgent;
}

/** A row that is being read keeps the place it had when it was opened. */
export interface HeldRow {
  key: string;
  state: TermAgentState;
}

export interface AgentGroup {
  /** The phase; empty for agents without one. */
  title: string;
  /** Its number among the phases of the workflow, from 1; 0 for agents without one. */
  n: number;
  rows: AgentRow[];
  /** Folded under one line. */
  finished: AgentRow[];
}

/**
 * The agents of one run (or those the session started itself) by phase, in the order of the phases: running, then
 * failed, stopped and without an end; the finished ones apart. Within a state the order never changes, so a row moves
 * only when its state does.
 */
export function groupAgents(
  order: AgentOrder,
  run: string | undefined,
  phases: readonly string[],
  agents: readonly TermAgent[],
  held: HeldRow | null = null,
): AgentGroup[] {
  const titles = [...phases];
  for (const a of agents) if (a.phase !== undefined && !titles.includes(a.phase)) titles.push(a.phase);
  titles.push("");
  // The first look has no history: by the start, then by the id.
  const first = [...agents].sort((x, y) => (x.started_unix ?? Infinity) - (y.started_unix ?? Infinity) || (x.id < y.id ? -1 : 1));
  const rows = first.map((agent): AgentRow => ({ key: order.key(run, agent), run, agent }));
  const stateOf = (r: AgentRow): TermAgentState => (held?.key === r.key ? held.state : r.agent.state);
  rows.sort((x, y) => RANK[stateOf(x)] - RANK[stateOf(y)] || order.place(x.key) - order.place(y.key));
  return titles
    .map((title, i): AgentGroup => {
      const mine = rows.filter((r) => (r.agent.phase ?? "") === title);
      return {
        title,
        n: title === "" ? 0 : i + 1,
        rows: mine.filter((r) => stateOf(r) !== "finished"),
        finished: mine.filter((r) => stateOf(r) === "finished"),
      };
    })
    .filter((g) => g.rows.length + g.finished.length > 0);
}

/** How a phase stands: "4 finished", or "3 running, 1 failed" (the finished ones then have a line of their own). */
export function phaseText(g: AgentGroup): string {
  const n = (state: TermAgentState): number => g.rows.filter((r) => r.agent.state === state).length;
  const parts: [number, string][] = [
    [n("open"), "running"],
    [n("failed"), "failed"],
    [n("stopped"), "stopped"],
    [n("no-end"), "with no end recorded"],
  ];
  const said = parts.filter(([k]) => k > 0).map(([k, word]) => `${k} ${word}`);
  return said.length > 0 ? said.join(", ") : `${g.rows.length + g.finished.length} finished`;
}

/**
 * The workflows that stand open in the list: every one that runs, the newest, and those that already stood open while
 * the list is looked at (`kept`), so a new workflow folds nothing away under the reader. The rest is older. The daemon
 * sends the newest first.
 */
export function splitRuns(a: TermAgentsAnswer, kept: ReadonlySet<string>): { runs: TermAgentRun[]; earlier: TermAgentRun[] } {
  const runs = a.runs.filter((r, i) => i === 0 || r.status === "open" || kept.has(r.id));
  return { runs, earlier: a.runs.filter((r) => !runs.includes(r)) };
}

/** "3 earlier workflows". */
export const earlierText = (runs: readonly TermAgentRun[]): string => count(runs.length, "earlier workflow");

/** The run of a workflow's line in the conversation. */
export const runOfTask = (a: TermAgentsAnswer | null, taskId: string | null): TermAgentRun | null =>
  taskId === null ? null : (a?.runs.find((r) => r.task_id === taskId) ?? null);
