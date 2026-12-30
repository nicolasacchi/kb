// AGENTSUI - the client of the two routes that say what the agents of a terminal's session do:
// `GET /api/terms/{id}/agents` (`kb-agents/1`) and `GET /api/terms/{id}/agents/{agent}/tail` (one agent's
// turns, in the shape of the live tail). The wire is documented in docs/http-api.md; its types are generated.
//
// The answers hold session content (labels, the first line of a command, turns): they live in TanStack only
// (see `useTermAgents`), and are never logged or put in a key, a toast or an error message. A daemon without
// the routes answers 404. That is no error for the page: there is then nothing to show.

import { parseTail, unavailableTail, type TailAnswer } from "./convTail";
import { currentDaemonBase } from "./base";
import { decodeRows, isRecord, num, oneOf, str } from "./decode";
import type { TermAgent } from "./generated/TermAgent";
import type { TermAgentRun } from "./generated/TermAgentRun";
import type { TermAgentRunStatus } from "./generated/TermAgentRunStatus";
import type { TermAgentsAnswer } from "./generated/TermAgentsAnswer";
import type { TermAgentsReason } from "./generated/TermAgentsReason";
import type { TermAgentState } from "./generated/TermAgentState";
import type { TermAgentTool } from "./generated/TermAgentTool";
import type { TermAgentWhy } from "./generated/TermAgentWhy";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

export const AGENTS_SCHEMA = "kb-agents/1";

const STATES: readonly TermAgentState[] = ["open", "finished", "failed", "stopped", "no-end"];
const STATUSES: readonly TermAgentRunStatus[] = ["open", "completed", "failed", "killed", "ended", "no-end"];
export const AGENTS_REASONS: readonly TermAgentsReason[] = ["unbound", "unsupported-harness", "not-found", "runner-too-old", "unavailable"];
export const AGENT_WHYS: readonly TermAgentWhy[] = ["limit", "error"];

export const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);

/** The fields of `keys` that are numbers. One that is not known is absent on the wire, and stays absent. */
export function numbers<K extends string>(v: Record<string, unknown>, keys: readonly K[]): Partial<Record<K, number>> {
  const out: Partial<Record<K, number>> = {};
  for (const k of keys) {
    const n = num(v[k]);
    if (n !== null) out[k] = n;
  }
  return out;
}

export function texts<K extends string>(v: Record<string, unknown>, keys: readonly K[]): Partial<Record<K, string>> {
  const out: Partial<Record<K, string>> = {};
  for (const k of keys) {
    const s = str(v[k]);
    if (s !== null) out[k] = s;
  }
  return out;
}

function toolOf(v: unknown): TermAgentTool | null {
  const name = isRecord(v) ? str(v.name) : null;
  return isRecord(v) && name !== null ? { name, ...texts(v, ["target"]), ...numbers(v, ["at_unix"]) } : null;
}

function agentOf(v: unknown): TermAgent | null {
  if (!isRecord(v)) return null;
  const id = str(v.id);
  const state = oneOf(v.state, STATES);
  if (!id || state === null) return null;
  const why = oneOf(v.why, AGENT_WHYS);
  const last = toolOf(v.last_tool);
  const open = isRecord(v.pending) ? v.pending : null;
  const openName = open === null ? null : str(open.name);
  return {
    id,
    label: str(v.label) || id,
    ...texts(v, ["phase", "agent_type", "model", "parent"]),
    tries: num(v.tries) ?? 1,
    earlier_ids: strings(v.earlier_ids),
    state,
    ...(why !== null ? { why } : {}),
    readable: v.readable === true,
    ...numbers(v, ["started_unix", "ended_unix", "duration_ms", "last_write_unix", "tools", "errors", "output_tokens", "context_tokens"]),
    ...(open !== null && openName !== null
      ? { pending: { count: num(open.count) ?? 1, name: openName, ...texts(open, ["target"]), ...numbers(open, ["since_unix"]) } }
      : {}),
    ...(last !== null ? { last_tool: last } : {}),
    // The first sentence of what it gave back, or of its error; absent from an older daemon.
    ...texts(v, ["said"]),
  };
}

function runOf(v: unknown): TermAgentRun | null {
  if (!isRecord(v)) return null;
  const id = str(v.id);
  const status = oneOf(v.status, STATUSES);
  if (!id || status === null) return null;
  const c = isRecord(v.counts) ? v.counts : null;
  return {
    id,
    ...texts(v, ["name", "task_id"]),
    status,
    phases: strings(v.phases),
    ...numbers(v, ["started_unix", "ended_unix", "duration_ms"]),
    ...(c !== null
      ? {
          counts: {
            open: num(c.open) ?? 0,
            finished: num(c.finished) ?? 0,
            failed: num(c.failed) ?? 0,
            stopped: num(c.stopped) ?? 0,
            no_end: num(c.no_end) ?? 0,
            // How many of the failed ones stopped on a usage limit, from a daemon that says so.
            ...numbers(c, ["limit"]),
          },
        }
      : {}),
    agents_omitted: v.agents_omitted === true,
    agents: decodeRows(v.agents, agentOf).ok,
    ...texts(v, ["said"]),
  };
}

/** An answer in the shape the page needs; null when it is not one of this route. A row off its shape is left out. */
export function parseAgents(body: unknown): TermAgentsAnswer | null {
  if (!isRecord(body) || body.schema !== AGENTS_SCHEMA || typeof body.available !== "boolean") return null;
  const asOf = num(body.as_of_unix);
  if (asOf === null) return null;
  const { available } = body;
  const reason = available ? null : (oneOf(body.reason, AGENTS_REASONS) ?? "unavailable");
  return {
    schema: AGENTS_SCHEMA,
    available,
    ...(reason !== null ? { reason } : {}),
    as_of_unix: asOf,
    ...texts(body, ["session_id"]),
    open: num(body.open) ?? 0,
    partial: body.partial === true,
    more: num(body.more) ?? 0,
    runs: decodeRows(body.runs, runOf).ok,
    direct: decodeRows(body.direct, agentOf).ok,
  };
}

export const agentsRequest = (signal?: AbortSignal): RequestInit => ({
  headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
  cache: "no-store",
  ...(signal ? { signal } : {}),
});

export const agentsUrl = (termId: string): string => `${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/agents`;

/**
 * One read of the list. `run` asks for the agents of an older run too. Null = this daemon has no such list for us
 * (it predates the route, or refuses). Throws only when nothing can be said: the network, or a daemon in trouble.
 * What was read before stays on the page then.
 */
export async function fetchTermAgents(termId: string, run?: string, signal?: AbortSignal): Promise<TermAgentsAnswer | null> {
  const res = await fetch(`${agentsUrl(termId)}${run !== undefined ? `?${new URLSearchParams({ run })}` : ""}`, agentsRequest(signal));
  if (res.status >= 500) throw new Error(`agents ${res.status}`);
  if (!res.ok) return null;
  return parseAgents(await res.json().catch(() => null));
}

/** One read of an agent's turns. `run`: the run it is listed under; absent for one the session started itself. Never throws. */
export async function fetchAgentTail(
  termId: string,
  agent: string,
  run: string | undefined,
  cursor: string | undefined,
  signal?: AbortSignal,
): Promise<TailAnswer> {
  const qs = new URLSearchParams();
  if (run !== undefined) qs.set("run", run);
  if (cursor !== undefined) qs.set("cursor", cursor);
  const q = qs.toString();
  try {
    const res = await fetch(`${agentsUrl(termId)}/${encodeURIComponent(agent)}/tail${q ? `?${q}` : ""}`, agentsRequest(signal));
    // 404: the pair is not in the list of this terminal's session.
    if (!res.ok) return unavailableTail(null, res.status === 404 ? "not-found" : "tail-unavailable");
    return parseTail(await res.json(), null);
  } catch {
    return unavailableTail(null);
  }
}
