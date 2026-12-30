// AGENTVIEW - the client of the three routes that say what one agent was asked, did and gave back:
// `GET /api/terms/{id}/agents/{agent}/about` (`kb-agent-about/1`), `/asked` (the whole request) and `/steps` (the
// steps of one kind). The daemon reads them from the agent's log and says what is there; nothing is made of it here.
// The types are generated from the daemon's own.
//
// The answers hold session content: they live in TanStack only (`useAgentAbout`), and are never logged or put in a
// key, a toast or an error message. A daemon without the routes answers 404, and so does one whose list no longer has
// the agent: null, and the page shows what the list says. A kind of step or value this page does not know is left out.

import { decodeRows, isRecord, num, oneOf, str } from "./decode";
import type { TermAgentAbout } from "./generated/TermAgentAbout";
import type { TermAgentAsked } from "./generated/TermAgentAsked";
import type { TermAgentAskedText } from "./generated/TermAgentAskedText";
import type { TermAgentField } from "./generated/TermAgentField";
import type { TermAgentGave } from "./generated/TermAgentGave";
import type { TermAgentGroup } from "./generated/TermAgentGroup";
import type { TermAgentLater } from "./generated/TermAgentLater";
import type { TermAgentRef } from "./generated/TermAgentRef";
import type { TermAgentsReason } from "./generated/TermAgentsReason";
import type { TermAgentStep } from "./generated/TermAgentStep";
import type { TermAgentStepKind } from "./generated/TermAgentStepKind";
import type { TermAgentStepResult } from "./generated/TermAgentStepResult";
import type { TermAgentSteps } from "./generated/TermAgentSteps";
import type { TermAgentText } from "./generated/TermAgentText";
import type { TermAgentTrouble } from "./generated/TermAgentTrouble";
import type { TermAgentValue } from "./generated/TermAgentValue";
import { AGENT_WHYS, AGENTS_REASONS, agentsRequest, agentsUrl, numbers, strings, texts } from "./termAgents";

export const ABOUT_SCHEMA = "kb-agent-about/1";
export const ASKED_SCHEMA = "kb-agent-asked/1";
export const STEPS_SCHEMA = "kb-agent-steps/1";

const KINDS: readonly TermAgentStepKind[] = ["changed", "check", "commit", "pull", "read", "look", "web", "agent", "command", "other"];
const RESULTS: readonly TermAgentStepResult[] = ["ok", "failed", "open", "unclear"];
/** The wire goes three levels down; a value that goes further is not drawn. */
const MAX_DEPTH = 6;

function textOf(v: unknown): TermAgentText | null {
  const text = isRecord(v) ? str(v.text) : null;
  return isRecord(v) && text !== null ? { text, cut: v.cut === true } : null;
}

function laterOf(v: unknown): TermAgentLater | null {
  const t = textOf(v);
  return isRecord(v) && t !== null ? { ...numbers(v, ["at_unix"]), ...texts(v, ["from"]), ...t } : null;
}

function refOf(v: unknown): TermAgentRef | null {
  const id = isRecord(v) ? str(v.id) : null;
  return isRecord(v) && id ? { id, label: str(v.label) || id } : null;
}

function askedOf(v: unknown): TermAgentAsked | null {
  if (!isRecord(v)) return null;
  const text = str(v.text);
  if (text === null) return null;
  const operator = textOf(v.operator);
  const context = textOf(v.context);
  return {
    first: str(v.first) ?? text,
    text,
    cut: v.cut === true,
    chars: num(v.chars) ?? text.length,
    ...(operator !== null ? { operator } : {}),
    ...(context !== null ? { context } : {}),
    later: decodeRows(v.later, laterOf).ok,
    later_more: num(v.later_more) ?? 0,
    after: decodeRows(v.after, refOf).ok,
  };
}

function groupOf(v: unknown): TermAgentGroup | null {
  if (!isRecord(v)) return null;
  const kind = oneOf(v.kind, KINDS);
  const count = num(v.count);
  return kind === null || count === null ? null : { kind, count, calls: num(v.calls) ?? count, failed: num(v.failed) ?? 0 };
}

const fieldsOf = (v: unknown, depth: number): TermAgentField[] => decodeRows(v, (f) => fieldOf(f, depth)).ok;

function valueOf(v: unknown, depth: number): TermAgentValue | null {
  if (!isRecord(v) || depth > MAX_DEPTH) return null;
  const text = str(v.text);
  switch (v.kind) {
    case "text":
      return text === null ? null : { kind: "text", text };
    case "number":
      return text === null ? null : { kind: "number", text };
    case "flag":
      return typeof v.on === "boolean" ? { kind: "flag", on: v.on } : null;
    case "list":
      return { kind: "list", items: strings(v.items), more: num(v.more) ?? 0 };
    case "records":
      return { kind: "records", records: decodeRows(v.records, (r) => (Array.isArray(r) ? fieldsOf(r, depth + 1) : null)).ok, more: num(v.more) ?? 0 };
    case "record":
      return { kind: "record", fields: fieldsOf(v.fields, depth + 1) };
    case "empty":
      return { kind: "empty" };
    default:
      return null;
  }
}

function fieldOf(v: unknown, depth: number): TermAgentField | null {
  if (!isRecord(v)) return null;
  const value = valueOf(v.value, depth);
  const name = str(v.name) ?? "";
  return value === null ? null : { name, label: str(v.label) ?? name, value };
}

function gaveOf(v: unknown): TermAgentGave | null {
  if (!isRecord(v)) return null;
  const fields = Array.isArray(v.fields) ? fieldsOf(v.fields, 1) : null;
  const text = str(v.text);
  if (fields === null && text === null) return null;
  return {
    ...numbers(v, ["at_unix"]),
    times: num(v.times) ?? 1,
    worked_on: v.worked_on === true,
    first: str(v.first) ?? "",
    ...(fields !== null ? { fields } : { text: text ?? "" }),
    cut: v.cut === true,
  };
}

function troubleOf(v: unknown): TermAgentTrouble | null {
  const why = isRecord(v) ? oneOf(v.why, AGENT_WHYS) : null;
  return isRecord(v) && why !== null ? { why, ...numbers(v, ["at_unix"]), ...texts(v, ["text"]) } : null;
}

interface Head {
  available: boolean;
  reason?: TermAgentsReason;
  as_of_unix: number;
}

function headOf(body: unknown, schema: string): { v: Record<string, unknown>; head: Head } | null {
  if (!isRecord(body) || body.schema !== schema || typeof body.available !== "boolean") return null;
  const as_of_unix = num(body.as_of_unix);
  if (as_of_unix === null) return null;
  const { available } = body;
  return { v: body, head: { available, ...(available ? {} : { reason: oneOf(body.reason, AGENTS_REASONS) ?? "unavailable" }), as_of_unix } };
}

export function parseAbout(body: unknown): TermAgentAbout | null {
  const h = headOf(body, ABOUT_SCHEMA);
  if (h === null) return null;
  const { v, head } = h;
  const base = { schema: ABOUT_SCHEMA, ...head, ...texts(v, ["rev"]), partial: v.partial === true };
  if (v.unchanged === true) return { ...base, unchanged: true };
  const asked = askedOf(v.asked);
  const steps = isRecord(v.did) ? num(v.did.steps) : null;
  const gave = gaveOf(v.gave);
  const said = isRecord(v.words) ? str(v.words.text) : null;
  const trouble = troubleOf(v.trouble);
  return {
    ...base,
    ...(asked !== null ? { asked } : {}),
    ...(isRecord(v.did) && steps !== null ? { did: { steps, groups: decodeRows(v.did.groups, groupOf).ok } } : {}),
    ...(gave !== null ? { gave } : {}),
    ...(isRecord(v.words) && said !== null ? { words: { ...numbers(v.words, ["at_unix"]), text: said } } : {}),
    ...(trouble !== null ? { trouble } : {}),
  };
}

export function parseAsked(body: unknown): TermAgentAskedText | null {
  const h = headOf(body, ASKED_SCHEMA);
  return h === null ? null : { schema: ASKED_SCHEMA, ...h.head, ...texts(h.v, ["text"]), cut: h.v.cut === true };
}

function stepOf(v: unknown): TermAgentStep | null {
  if (!isRecord(v)) return null;
  const n = num(v.n);
  const tool = str(v.tool);
  const result = oneOf(v.result, RESULTS);
  return n === null || tool === null || result === null ? null : { n, ...numbers(v, ["at_unix"]), tool, ...texts(v, ["target"]), result, ...texts(v, ["note"]) };
}

export function parseSteps(body: unknown): TermAgentSteps | null {
  const h = headOf(body, STEPS_SCHEMA);
  if (h === null) return null;
  const kind = oneOf(h.v.kind, KINDS);
  const steps = decodeRows(h.v.steps, stepOf).ok;
  return {
    schema: STEPS_SCHEMA,
    ...h.head,
    partial: h.v.partial === true,
    ...(kind !== null ? { kind } : {}),
    total: num(h.v.total) ?? steps.length,
    more: num(h.v.more) ?? 0,
    steps,
  };
}

/** Throws when nothing can be said: the network, or a daemon in trouble. Null = this daemon has it not for us. */
async function read<T>(url: string, parse: (body: unknown) => T | null, signal?: AbortSignal): Promise<T | null> {
  const res = await fetch(url, agentsRequest(signal));
  if (res.status >= 500) throw new Error(`agent ${res.status}`);
  if (!res.ok) return null;
  return parse(await res.json().catch(() => null));
}

function urlOf(termId: string, agent: string, route: string, q: Record<string, string | undefined>): string {
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) if (v !== undefined) qs.set(k, v);
  const s = qs.toString();
  return `${agentsUrl(termId)}/${encodeURIComponent(agent)}/${route}${s ? `?${s}` : ""}`;
}

/** `rev`: of the answer held here; the daemon then says only `unchanged` while it is still the same. */
export const fetchAgentAbout = (termId: string, agent: string, run: string | undefined, rev: string | undefined, signal?: AbortSignal): Promise<TermAgentAbout | null> =>
  read(urlOf(termId, agent, "about", { run, rev }), parseAbout, signal);

export const fetchAgentAsked = (termId: string, agent: string, run: string | undefined, signal?: AbortSignal): Promise<TermAgentAskedText | null> =>
  read(urlOf(termId, agent, "asked", { run }), parseAsked, signal);

export const fetchAgentSteps = (termId: string, agent: string, run: string | undefined, kind: TermAgentStepKind, signal?: AbortSignal): Promise<TermAgentSteps | null> =>
  read(urlOf(termId, agent, "steps", { run, kind }), parseSteps, signal);
