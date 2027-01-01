// `GET /api/terms/typed?ids=`: whether the input box of each agent holds text. Yes, no or unknown; the text itself
// never leaves the runner.

import { currentDaemonBase } from "../../api/base";
import type { TermTypedAnswer } from "../../api/generated/TermTypedAnswer";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";

/** The daemon's bound of ids in one request. */
const MAX_IDS = 64;

/** A read that cannot be answered says "nothing is known", never "empty". */
export async function fetchTyped(ids: readonly string[], signal?: AbortSignal): Promise<ReadonlyMap<string, boolean | null>> {
  const out = new Map<string, boolean | null>();
  if (ids.length === 0) return out;
  // Ids are `[a-z0-9]`: nothing to encode, and the daemon takes the commas as they are.
  const res = await fetch(`${currentDaemonBase()}/api/terms/typed?ids=${ids.slice(0, MAX_IDS).join(",")}`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    cache: "no-store",
    ...(signal ? { signal } : {}),
  });
  if (!res.ok) return out;
  const body = (await res.json()) as Partial<TermTypedAnswer>;
  for (const t of Array.isArray(body.terms) ? body.terms : []) {
    if (typeof t?.id === "string") out.set(t.id, typeof t.typed === "boolean" ? t.typed : null);
  }
  return out;
}
