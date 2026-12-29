// AGENTSUI - what the Agents panel says of an answer of `GET /api/terms/{id}/agents`. Pure: no React, no clock of
// its own. An age of something that runs is counted from `as_of_unix`, when the daemon read the files; an age of
// something that ended goes on counting, so its caller passes `nowUnix` on the same clock (`clockOf`).
//
// Only what the files say is said. A figure that is not known is absent from the answer and is left out here: it is
// never 0. "no news for 5 min" is a figure and no state: a long command writes nothing.

import type { TermAgent } from "../../api/generated/TermAgent";
import type { TermAgentRun } from "../../api/generated/TermAgentRun";
import type { TermAgentsAnswer } from "../../api/generated/TermAgentsAnswer";
import type { TermAgentState } from "../../api/generated/TermAgentState";

/** The line stays this long after the last agent ended. */
export const RECENT_SECS = 600;
/** An open agent with no call open is "no news" after this long without a write. */
export const QUIET_SECS = 60;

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

const ago = (secs: number): string => (secs < 5 ? "now" : `${span(secs)} ago`);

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

/** How an agent stands, in words. */
export function stateText(a: Pick<TermAgent, "state" | "why">): string {
  switch (a.state) {
    case "open":
      return "running";
    case "finished":
      return "finished";
    case "failed":
      return a.why === "limit" ? "stopped on a usage limit" : "stopped on an error";
    case "stopped":
      return "stopped";
    case "no-end":
      return "no end recorded";
  }
}

export interface AgentFacts {
  /** What it does, or how it ended. */
  doing: string;
  /** How long the open call runs, or how long ago it ended; empty when not known. */
  age: string;
  /** Small figures, in order. */
  figures: string[];
}

/** One row of the list, in words. `nowUnix` is `clockOf`. */
export function agentFacts(a: TermAgent, asOfUnix: number, nowUnix: number): AgentFacts {
  const figures: string[] = [];
  let doing = stateText(a);
  let age = "";
  const named = (t: { name: string; target?: string }, sep: string): string => (t.target ? `${t.name}${sep}${t.target}` : t.name);
  if (a.state === "open") {
    const p = a.pending;
    if (p !== undefined && p.count > 1) doing = `${p.count} calls open · oldest ${p.name}`;
    else if (p !== undefined) doing = named(p, " · ");
    else if (a.last_tool !== undefined) doing = `no call open · last: ${named(a.last_tool, " ")}`;
    if (p?.since_unix !== undefined) age = span(asOfUnix - p.since_unix);
    // An open call says by itself how long it has been quiet.
    else if (p === undefined && a.last_write_unix !== undefined && asOfUnix - a.last_write_unix >= QUIET_SECS) {
      figures.push(`no news for ${span(asOfUnix - a.last_write_unix)}`);
    }
  } else {
    const end = a.ended_unix ?? a.last_write_unix;
    if (end !== undefined) age = ago(nowUnix - end);
  }
  const again = tryText(a.tries);
  if (again !== "") figures.push(again);
  if (a.state !== "open" && a.duration_ms !== undefined) figures.push(`took ${span(a.duration_ms / 1000)}`);
  if (a.tools !== undefined) figures.push(count(a.tools, "call"));
  // Two different things: what it wrote, and the size of its context at the end. Never one for the other.
  if (a.output_tokens !== undefined) figures.push(`${tokens(a.output_tokens)} tokens`);
  else if (a.context_tokens !== undefined) figures.push(`context ${tokens(a.context_tokens)}`);
  return { doing, age, figures };
}

/** The head of an agent that is open larger: what it is and how it stands, and what it does. */
export function largeFacts(a: TermAgent, asOfUnix: number, nowUnix: number): { facts: string; doing: string } {
  const f = agentFacts(a, asOfUnix, nowUnix);
  const open = a.state === "open";
  const time = open ? (a.started_unix === undefined ? "" : `for ${span(nowUnix - a.started_unix)}`) : f.age;
  const facts = [a.phase ?? "", a.model === undefined ? "" : shortModel(a.model), [stateText(a), time].filter((x) => x !== "").join(" "), ...f.figures];
  let doing = "";
  if (open) doing = [f.doing, f.age].filter((x) => x !== "").join(" · ");
  else if (a.last_tool !== undefined) doing = `last call: ${a.last_tool.name}${a.last_tool.target ? ` ${a.last_tool.target}` : ""}`;
  return { facts: facts.filter((x) => x !== "").join(" · "), doing };
}

const NAMELESS = "workflow";
export const runName = (r: Pick<TermAgentRun, "name">): string => r.name ?? NAMELESS;

/** How a run stands, in words. */
export function runText(r: TermAgentRun, nowUnix: number): string {
  if (r.status === "open") return r.started_unix === undefined ? "open" : `open for ${span(nowUnix - r.started_unix)}`;
  const parts = [endText(r)];
  if (r.duration_ms !== undefined) parts.push(`took ${span(r.duration_ms / 1000)}`);
  if (r.ended_unix !== undefined) parts.push(ago(nowUnix - r.ended_unix));
  return parts.join(" · ");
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
  id: "open" | "finished" | "limit" | "failed" | "stopped";
  n: number;
  text: string;
  /** The phone's shorter form. */
  short: string;
}

const isRecent = (endUnix: number | undefined, nowUnix: number): boolean => endUnix !== undefined && nowUnix - endUnix < RECENT_SECS;

/** The run is open, or ended a short while ago. */
export function isCurrentRun(r: TermAgentRun, nowUnix: number): boolean {
  if (r.status === "open") return true;
  return r.status !== "no-end" && isRecent(r.ended_unix, nowUnix);
}

/**
 * What the one line says, about what goes on now: open runs, runs and agents that ended a short while ago. Empty =
 * no line. The agents of an open run count until it ends, however long ago they finished.
 */
export function lineParts(a: TermAgentsAnswer, nowUnix: number): LinePart[] {
  let [finished, limit, failed, stopped] = [0, 0, 0, 0];
  const one = (state: TermAgentState, why: TermAgent["why"]): void => {
    if (state === "finished") finished += 1;
    else if (state === "stopped") stopped += 1;
    else if (state === "failed" && why === "limit") limit += 1;
    else if (state === "failed") failed += 1;
  };
  for (const r of a.runs) {
    if (!isCurrentRun(r, nowUnix)) continue;
    if (!r.agents_omitted) for (const x of r.agents) one(x.state, x.why);
    else if (r.counts) {
      finished += r.counts.finished;
      failed += r.counts.failed;
      stopped += r.counts.stopped;
    }
  }
  for (const x of a.direct) if (isRecent(x.ended_unix, nowUnix)) one(x.state, x.why);
  const parts: LinePart[] = [
    { id: "open", n: a.open, text: `${a.open} running`, short: `${a.open} running` },
    { id: "finished", n: finished, text: `${finished} finished`, short: `${finished} done` },
    { id: "limit", n: limit, text: `${limit} stopped on a limit`, short: `${limit} on a limit` },
    { id: "failed", n: failed, text: `${failed} failed`, short: `${failed} failed` },
    { id: "stopped", n: stopped, text: `${stopped} stopped`, short: `${stopped} stopped` },
  ];
  return parts.filter((p) => p.n > 0);
}

// ----- the list -----

/** Every name an agent of the answer is known by, folded: a captured subagent of one of them is the same agent. */
export function agentNames(a: TermAgentsAnswer | null): ReadonlySet<string> {
  const out = new Set<string>();
  const add = (x: TermAgent): void => {
    for (const n of [x.id, ...x.earlier_ids]) out.add(foldName(n));
  };
  for (const r of a?.runs ?? []) r.agents.forEach(add);
  a?.direct.forEach(add);
  return out;
}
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

/**
 * Where a row was when it was opened: among what goes on now, or in a fold of older ones. It stays there while it
 * is read, or it would leave the fold that was just opened, or go away with its run.
 */
export interface HeldPlace {
  key: string;
  run: string | undefined;
  place: AgentPlace;
}
export type AgentPlace = "now" | "earlier";

export interface AgentGroup {
  /** The phase; empty for agents without one. */
  title: string;
  rows: AgentRow[];
  /** Folded under one line. */
  finished: AgentRow[];
}

/**
 * The agents of one run (or those the session started itself) by phase: running, then failed, stopped and without
 * an end; the finished ones apart. Within a state the order never changes, so a row moves only when its state does.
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
  // The phase that came last is the one that works now.
  titles.reverse().push("");
  // The first look has no history: by the start, then by the id.
  const first = [...agents].sort((x, y) => (x.started_unix ?? Infinity) - (y.started_unix ?? Infinity) || (x.id < y.id ? -1 : 1));
  const rows = first.map((agent): AgentRow => ({ key: order.key(run, agent), run, agent }));
  const stateOf = (r: AgentRow): TermAgentState => (held?.key === r.key ? held.state : r.agent.state);
  rows.sort((x, y) => RANK[stateOf(x)] - RANK[stateOf(y)] || order.place(x.key) - order.place(y.key));
  return titles
    .map((title): AgentGroup => {
      const mine = rows.filter((r) => (r.agent.phase ?? "") === title);
      return {
        title,
        rows: mine.filter((r) => stateOf(r) !== "finished"),
        finished: mine.filter((r) => stateOf(r) === "finished"),
      };
    })
    .filter((g) => g.rows.length + g.finished.length > 0);
}

/**
 * What goes on now, and what is older and folded away: the runs that are open or ended a short while ago, and the
 * same for the agents the session started itself. What is being read (`held`) stays where it was opened. A run that
 * stays among the current ones can come without its agents (`agents_omitted`) once a newer one has begun.
 */
export function splitAnswer(
  order: AgentOrder,
  a: TermAgentsAnswer,
  nowUnix: number,
  held: HeldPlace | null = null,
): { runs: TermAgentRun[]; earlierRuns: TermAgentRun[]; direct: TermAgent[]; earlierDirect: TermAgent[] } {
  const stays = held?.place === "now";
  const holds = (x: TermAgent): boolean => held !== null && held.run === undefined && order.key(undefined, x) === held.key;
  const runs = a.runs.filter((r) => (held?.run === r.id ? stays : !r.agents_omitted && isCurrentRun(r, nowUnix)));
  const direct = a.direct.filter((x) => (holds(x) ? stays : x.state === "open" || isRecent(x.ended_unix, nowUnix)));
  return { runs, earlierRuns: a.runs.filter((r) => !runs.includes(r)), direct, earlierDirect: a.direct.filter((x) => !direct.includes(x)) };
}

/** "2 earlier runs · 18 agents finished · 1 failed". */
export function earlierText(runs: readonly TermAgentRun[]): string {
  let [finished, failed] = [0, 0];
  for (const r of runs) {
    finished += r.counts?.finished ?? 0;
    failed += r.counts?.failed ?? 0;
  }
  return [count(runs.length, "earlier run"), ...(finished > 0 ? [`${count(finished, "agent")} finished`] : []), ...(failed > 0 ? [`${failed} failed`] : [])].join(" · ");
}

/** The agent behind a key, wherever it is in the answer. */
export function findAgent(order: AgentOrder, a: TermAgentsAnswer, key: string): AgentRow | null {
  for (const agent of a.direct) if (order.key(undefined, agent) === key) return { key, run: undefined, agent };
  for (const r of a.runs) for (const agent of r.agents) if (order.key(r.id, agent) === key) return { key, run: r.id, agent };
  return null;
}

// ----- the table of a finished workflow -----

export const runOfTask = (a: TermAgentsAnswer | null, taskId: string | null): TermAgentRun | null =>
  taskId === null ? null : (a?.runs.find((r) => r.task_id === taskId) ?? null);

const TABLE_RANK: Record<TermAgentState, number> = { failed: 0, stopped: 1, "no-end": 2, open: 3, finished: 4 };

/** The agents of a run, failures first, then in the order of the phases. */
export function tableRows(r: TermAgentRun): TermAgent[] {
  const phase = (a: TermAgent): number => {
    const i = r.phases.indexOf(a.phase ?? "");
    return i < 0 ? r.phases.length : i;
  };
  return r.agents
    .map((a, i) => ({ a, i }))
    .sort((x, y) => TABLE_RANK[x.a.state] - TABLE_RANK[y.a.state] || phase(x.a) - phase(y.a) || x.i - y.i)
    .map((x) => x.a);
}
