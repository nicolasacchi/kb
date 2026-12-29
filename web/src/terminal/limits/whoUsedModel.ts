// Who used the plan, as words. Pure: every figure comes from `GET /api/usage-by-session`. Shown,
// never scored: nothing here orders sessions anywhere else.

import type { UsageBySessionReply } from "../../api/generated/UsageBySessionReply";
import type { UsageSessionRow } from "../../api/generated/UsageSessionRow";
import type { UsageTokens } from "../../api/generated/UsageTokens";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { providerName } from "./limitsModel";

/** The windows that can be asked for. */
export type UsageSpan = UsageBySessionReply["window"];

export const SPANS: readonly { span: UsageSpan; label: string }[] = [
  { span: "5h", label: "5 hours" },
  { span: "7d", label: "7 days" },
];

/** What every view says first: the shares are not the plan's own. */
export const GUIDE = "kb counts tokens, the plan counts its own way. The shares are a guide.";

const UNITS: readonly (readonly [number, string])[] = [
  [1e3, " k"],
  [1e6, " M"],
  [1e9, " B"],
];

/** "950", "9.5 k", "12 k", "1.2 M": two digits are as exact as a guide needs. */
export function amount(n: number): string {
  let words = String(Math.round(n));
  for (const [size, unit] of UNITS) {
    // From here on the smaller unit would round to a thousand.
    if (n < size * 0.9995) break;
    const v = n / size;
    words = `${v < 9.95 ? String(Math.round(v * 10) / 10) : Math.round(v)}${unit}`;
  }
  return words;
}

export const tokenWords = (n: number): string => `${amount(n)} ${n === 1 ? "token" : "tokens"}`;

export const shareWords = (pct: number): string => (pct < 1 ? "under 1%" : `${Math.round(pct)}%`);

/** "1.2 M tokens, 34%" */
export const usedWords = (tokens: UsageTokens, pct: number): string => `${tokenWords(tokens.total)}, ${shareWords(pct)}`;

/** The four kinds, for the line under a name. */
export function kindWords(t: UsageTokens): string {
  return `in ${amount(t.input)}, out ${amount(t.output)}, cache read ${amount(t.cache_read)}, cache write ${amount(t.cache_write)}`;
}

/** A cost only the agent itself can have named. */
export const costWords = (usd: number): string => (usd < 0.01 ? "cost under $0.01" : `cost $${usd.toFixed(2)}`);

export const plural = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"}`;

export interface NamedSession {
  row: UsageSessionRow;
  name: string;
  /** The end of its id, only where another session of the list has the same name. */
  apart: string | null;
}

/** The sessions with their names; two with one name are told apart. `known` has the names terminals go by. */
export function nameSessions(rows: readonly UsageSessionRow[], known: ReadonlyMap<string, string>): NamedSession[] {
  const names = rows.map((row) => known.get(row.session_id) ?? row.name);
  const times = new Map<string, number>();
  for (const n of names) times.set(n, (times.get(n) ?? 0) + 1);
  return rows.map((row, i) => {
    const name = names[i] ?? row.name;
    // The end of the id: ids made in one minute begin alike.
    return { row, name, apart: (times.get(name) ?? 0) > 1 ? row.session_id.slice(-6) : null };
  });
}

/** The line under a session's name. */
export function sessionDetail(row: UsageSessionRow): string {
  const models = row.models.flatMap((m) => (m.model === null ? [] : [m.model]));
  const parts = [row.project, launchHarnessLabel(row.harness), [...new Set(models)].join(", ")];
  return parts.filter((p) => p !== "").join(" · ");
}

/** "3 January 2026" */
const dayWords = (unix: number): string =>
  new Date(unix * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" });

/** What is not in the figures, one sentence each. `plan` is null for all plans. */
export function notCovered(reply: UsageBySessionReply, plan: string | null): string[] {
  const { running, waiting, no_figures, older_left_out, unread, workflow_agents_since, workflow_agents_waiting } = reply.not_covered;
  const out: string[] = [];
  if (running > 0) {
    out.push(`${plural(running, "session")} at work now: the turn under way is counted when it ends.`);
  }
  if (waiting > 0) out.push(`${plural(waiting, "session")} not counted yet.`);
  if (no_figures.length > 0) {
    const who = no_figures.map((f) => `${f.sessions} of ${launchHarnessLabel(f.harness)}`).join(", ");
    out.push(`Sessions without figures: ${who}. The agent does not say how many tokens it used, or not when.`);
  }
  const unknown = reply.providers.find((p) => p.provider === null)?.tokens ?? 0;
  if (plan !== null && unknown > 0) {
    out.push(`${tokenWords(unknown)} of a plan nobody named: they are under All plans only.`);
  }
  if (older_left_out) out.push("There are more sessions than kb reads at once. The latest are counted.");
  if (unread > 0) out.push("Some stored sessions could not be read.");
  if (workflow_agents_since !== null) {
    out.push(`Agents of workflows are counted since ${dayWords(workflow_agents_since)}. A session last stored before then lacks them.`);
  }
  if (workflow_agents_waiting > 0) {
    out.push(`${plural(workflow_agents_waiting, "agent")} of workflows not counted yet, or not to their end.`);
  }
  out.push("Turns that were cleared or taken back, and calls an agent makes on the side, are not counted.");
  return out;
}

export interface PlanChoice {
  /** Null: all plans. */
  provider: string | null;
  name: string;
}

/** All plans first, then those of the strip, then those only the figures name. */
export function planChoices(strip: readonly string[], reply: UsageBySessionReply | null | undefined, picked: string | null): PlanChoice[] {
  const used = (reply?.providers ?? []).flatMap((p) => (p.provider === null ? [] : [p.provider]));
  const ids = new Set([...strip, ...used, ...(picked === null ? [] : [picked])]);
  return [{ provider: null, name: "All plans" }, ...[...ids].map((provider) => ({ provider, name: providerName(provider) }))];
}
