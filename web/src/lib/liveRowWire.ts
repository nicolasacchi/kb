// GLANCE3 - accessors over the generated live-status row's `request`, `name` and `name_source` (GLANCE1).
//
// The types are the generated ones; nothing here widens or re-declares the wire shape. Every accessor tolerates
// a field being absent (an older daemon during a deploy) and re-validates what is present: the page renders
// strings as text and never trusts a wire shape it did not check. The display NAME is the daemon's ladder; the
// only client fallback is the pre-GLANCE1 `project`/`title`/`cwd`/id chain for a daemon that sends no `name`.

import type { BlockedRequest } from "../api/generated/BlockedRequest";
import type { NameSource } from "../api/generated/NameSource";
import type { RequestKind } from "../api/generated/RequestKind";
import type { LiveStatusRow } from "../api/sessions";

export type LiveRequest = BlockedRequest;
export type LiveRequestKind = RequestKind;
export type LiveNameSource = NameSource;
/** Kept as an alias so call sites read the one generated row type. */
export type LiveRowX = LiveStatusRow;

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
  const r = row.request as unknown;
  if (typeof r !== "object" || r === null) return undefined;
  const o = r as Record<string, unknown>;
  if (typeof o.kind !== "string" || !KINDS.includes(o.kind)) return undefined;
  const options = Array.isArray(o.options)
    ? o.options.map(text).filter((s): s is string => s !== undefined).slice(0, MAX_REQUEST_OPTIONS)
    : [];
  const tool = text(o.tool);
  const askedBy = text(o.asked_by);
  const summary = text(o.summary);
  const question = text(o.question);
  return {
    kind: o.kind as LiveRequestKind,
    ...(tool ? { tool } : {}),
    ...(askedBy ? { asked_by: askedBy } : {}),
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
  const x = row;
  const name = text(x.name);
  if (name) {
    const src = typeof x.name_source === "string" && NAME_SOURCES.includes(x.name_source) ? x.name_source : undefined;
    return { text: name, fallback: src === "fallback" };
  }
  return { text: row.project || row.title || row.cwd || row.session_id, fallback: false };
}
