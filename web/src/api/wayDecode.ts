// WAYS-SEEN: a link between two sessions, as the terminals list has it.
import type { SessionWay } from "./generated/SessionWay";
import { isRecord, num, oneOf, str } from "./decode";

const KINDS: readonly SessionWay["kind"][] = ["way", "back", "continued", "handover", "part", "started", "question", "same"];
const BY: readonly SessionWay["by"][] = ["you", "agent", "tool", "unknown"];
const STATES: readonly SessionWay["state"][] = ["planned", "opened", "failed"];
const PROOFS: readonly SessionWay["proof"][] = ["marker", "shared-messages", "tool-pointer", "act", "parts"];

/** Null when it is not a link, or one of a kind this build has no words for. Total: it never throws. */
export function decodeWay(raw: unknown): SessionWay | null {
  if (!isRecord(raw)) return null;
  const kind = oneOf(raw.kind, KINDS);
  if (kind === null) return null;
  const session = str(raw.session_id);
  const term = str(raw.term);
  const title = str(raw.title);
  const at = num(raw.at_unix);
  const left = isRecord(raw.left_at) ? raw.left_at : {};
  const key = str(left.message_key);
  const n = num(left.n);
  return {
    kind,
    harness: str(raw.harness) ?? "",
    ...(session === null ? {} : { session_id: session }),
    ...(term === null ? {} : { term }),
    ...(title === null ? {} : { title }),
    captured: raw.captured === true && session !== null,
    left_at: { ...(key === null ? {} : { message_key: key }), ...(n === null || n < 1 ? {} : { n }) },
    by: oneOf(raw.by, BY) ?? "unknown",
    ...(at === null ? {} : { at_unix: at }),
    state: oneOf(raw.state, STATES) ?? "opened",
    proof: oneOf(raw.proof, PROOFS) ?? "act",
  };
}
