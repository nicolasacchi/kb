// GLANCE3 - the three live-status row fields the daemon adds (`request`, `name`, `name_source`) read through ONE
// local widening of the generated row type.
//
// DELETE THIS MODULE'S TYPES once `api/generated/LiveStatusRow.ts` carries `request`, `name` and `name_source`
// (the daemon unit that adds them regenerates it): `LiveRowX` then collapses to `LiveStatusRow` and the accessors
// below read the generated fields directly. The generated file is never edited by hand.
//
// Every accessor tolerates the fields being absent (an older daemon) and re-validates what is present: the page
// renders strings as text and never trusts a wire shape it did not check.

import type { LiveStatusRow } from "../api/sessions";

export type LiveRequestKind = "permission" | "question" | "plan";
export type LiveNameSource = "operator" | "native" | "derived" | "fallback";

export type LiveRequest = {
  kind: LiveRequestKind;
  tool?: string;
  summary?: string;
  question?: string;
  options?: string[];
};

export type LiveRowX = LiveStatusRow & {
  request?: LiveRequest;
  name?: string;
  name_source?: LiveNameSource;
};

export const MAX_REQUEST_OPTIONS = 4;

const KINDS: readonly string[] = ["permission", "question", "plan"];
const NAME_SOURCES: readonly string[] = ["operator", "native", "derived", "fallback"];

function text(v: unknown): string | undefined {
  if (typeof v !== "string") return undefined;
  const t = v.trim();
  return t ? t : undefined;
}

/** The row's pending request as the beat carried it, or `undefined` (absent or malformed). */
export function rowRequest(row: LiveStatusRow): LiveRequest | undefined {
  const r = (row as LiveRowX).request as unknown;
  if (typeof r !== "object" || r === null) return undefined;
  const o = r as Record<string, unknown>;
  if (typeof o.kind !== "string" || !KINDS.includes(o.kind)) return undefined;
  const options = Array.isArray(o.options)
    ? o.options.map(text).filter((s): s is string => s !== undefined).slice(0, MAX_REQUEST_OPTIONS)
    : [];
  const tool = text(o.tool);
  const summary = text(o.summary);
  const question = text(o.question);
  return {
    kind: o.kind as LiveRequestKind,
    ...(tool ? { tool } : {}),
    ...(summary ? { summary } : {}),
    ...(question ? { question } : {}),
    ...(options.length > 0 ? { options } : {}),
  };
}

/**
 * The row's display name and whether it is the muted folder-and-id fallback. Without a daemon `name` the
 * existing ladder applies (`project`, then `title`, `cwd`, `session_id`), and that is not a "fallback" look.
 */
export function rowName(row: LiveStatusRow): { text: string; fallback: boolean } {
  const x = row as LiveRowX;
  const name = text(x.name);
  if (name) {
    const src = typeof x.name_source === "string" && NAME_SOURCES.includes(x.name_source) ? x.name_source : undefined;
    return { text: name, fallback: src === "fallback" };
  }
  return { text: row.project || row.title || row.cwd || row.session_id, fallback: false };
}
