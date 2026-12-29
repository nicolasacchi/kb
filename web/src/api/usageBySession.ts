// The SPA client of `GET /api/usage-by-session` (terminal tier): whose tokens the last hours were.
// The shapes are the daemon's generated types; the decoder is total, so a body of another daemon
// version never throws.

import { currentDaemonBase } from "./base";
import { decodeRows, isRecord, num, oneOf, str } from "./decode";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "./terms";
import type { UsageBySessionReply } from "./generated/UsageBySessionReply";
import type { UsageModelRow } from "./generated/UsageModelRow";
import type { UsageNoFigures } from "./generated/UsageNoFigures";
import type { UsageNotCovered } from "./generated/UsageNotCovered";
import type { UsageProjectRow } from "./generated/UsageProjectRow";
import type { UsageProviderRow } from "./generated/UsageProviderRow";
import type { UsageSessionRow } from "./generated/UsageSessionRow";
import type { UsageTokens } from "./generated/UsageTokens";

function decodeTokens(raw: unknown): UsageTokens | null {
  if (!isRecord(raw)) return null;
  const total = num(raw.total);
  if (total === null) return null;
  return {
    input: num(raw.input) ?? 0,
    output: num(raw.output) ?? 0,
    cache_read: num(raw.cache_read) ?? 0,
    cache_write: num(raw.cache_write) ?? 0,
    total,
  };
}

function decodeProvider(raw: unknown): UsageProviderRow | null {
  if (!isRecord(raw)) return null;
  const tokens = num(raw.tokens);
  return tokens === null ? null : { provider: str(raw.provider), tokens };
}

function decodeModel(raw: unknown): UsageModelRow | null {
  if (!isRecord(raw)) return null;
  const tokens = num(raw.tokens);
  return tokens === null ? null : { model: str(raw.model), provider: str(raw.provider), tokens };
}

function decodeProject(raw: unknown): UsageProjectRow | null {
  if (!isRecord(raw)) return null;
  const project = str(raw.project);
  const tokens = decodeTokens(raw.tokens);
  if (project === null || tokens === null) return null;
  return {
    project,
    label: str(raw.label) ?? project,
    sessions: num(raw.sessions) ?? 0,
    tokens,
    share_pct: num(raw.share_pct) ?? 0,
    cost_usd: num(raw.cost_usd),
  };
}

function decodeSession(raw: unknown): UsageSessionRow | null {
  if (!isRecord(raw)) return null;
  const session_id = str(raw.session_id);
  const tokens = decodeTokens(raw.tokens);
  if (session_id === null || tokens === null) return null;
  return {
    session_id,
    name: str(raw.name) ?? session_id,
    project: str(raw.project) ?? "",
    harness: str(raw.harness) ?? "",
    models: decodeRows(raw.models, decodeModel).ok,
    tokens,
    share_pct: num(raw.share_pct) ?? 0,
    cost_usd: num(raw.cost_usd),
    last_at: num(raw.last_at) ?? 0,
  };
}

function decodeNoFigures(raw: unknown): UsageNoFigures | null {
  if (!isRecord(raw)) return null;
  const harness = str(raw.harness);
  const sessions = num(raw.sessions);
  return harness === null || sessions === null ? null : { harness, sessions };
}

function decodeNotCovered(raw: unknown): UsageNotCovered {
  const v = isRecord(raw) ? raw : {};
  return {
    no_figures: decodeRows(v.no_figures, decodeNoFigures).ok,
    waiting: num(v.waiting) ?? 0,
    running: num(v.running) ?? 0,
    older_left_out: v.older_left_out === true,
    unread: num(v.unread) ?? 0,
    workflow_agents_since: num(v.workflow_agents_since),
    workflow_agents_waiting: num(v.workflow_agents_waiting) ?? 0,
  };
}

/** The reply decoded; null when the body is not one. */
export function decodeUsageBySession(raw: unknown): UsageBySessionReply | null {
  if (!isRecord(raw)) return null;
  const window = oneOf(raw.window, ["5h", "7d", "day"] as const);
  const from = num(raw.from);
  const as_of = num(raw.as_of);
  const tokens = decodeTokens(raw.tokens);
  if (window === null || from === null || as_of === null || tokens === null) return null;
  const projects = decodeRows(raw.projects, decodeProject).ok;
  const sessions = decodeRows(raw.sessions, decodeSession).ok;
  return {
    window,
    from,
    as_of,
    provider: str(raw.provider),
    tokens,
    cost_usd: num(raw.cost_usd),
    providers: decodeRows(raw.providers, decodeProvider).ok,
    projects,
    projects_total: num(raw.projects_total) ?? projects.length,
    sessions,
    sessions_total: num(raw.sessions_total) ?? sessions.length,
    not_covered: decodeNotCovered(raw.not_covered),
  };
}

/** `provider` null asks for all plans. Null when this daemon has no such route, or its answer is no reply. */
export async function fetchUsageBySession(
  window: UsageBySessionReply["window"],
  provider: string | null,
  signal?: AbortSignal,
): Promise<UsageBySessionReply | null> {
  const query = new URLSearchParams({ window });
  if (provider !== null) query.set("provider", provider);
  return ask(query, signal);
}

/** The same for one day, whose two ends (unix seconds, the second one exclusive) the caller knows. */
export async function fetchUsageOfDay(since: number, until: number, signal?: AbortSignal): Promise<UsageBySessionReply | null> {
  return ask(new URLSearchParams({ window: "day", from: String(since), until: String(until) }), signal);
}

async function ask(query: URLSearchParams, signal?: AbortSignal): Promise<UsageBySessionReply | null> {
  const res = await fetch(`${currentDaemonBase()}/api/usage-by-session?${query.toString()}`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (res.status === 404) return null;
  if (!res.ok) throw await termsError(res);
  return decodeUsageBySession(await res.json());
}
