// The SPA client of `/api/terms/move/{sid}` (terminal tier): whether a session that runs outside kb can be moved
// here, and the press that moves it. The shapes are the daemon's generated types; the decoder is total, and a word
// this build does not know is never read as "it can" or "it did".

import { currentDaemonBase } from "./base";
import { isRecord, num, oneOf, str } from "./decode";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError, type LaunchBody } from "./terms";
import type { TermMove } from "./generated/TermMove";
import type { TermMoveLast } from "./generated/TermMoveLast";
import type { TermMoveWhy } from "./generated/TermMoveWhy";

const WHYS: readonly TermMoveWhy[] = ["in_use", "not_found", "not_sure", "no_room", "no_folder", "not_saved"];

function decodeLast(raw: unknown): TermMoveLast | undefined {
  if (!isRecord(raw)) return undefined;
  const no = num(raw.no);
  if (no === null) return undefined;
  const term = str(raw.term) ?? undefined;
  const end = oneOf(raw.end, ["moved", "nothing", "stopped", "still_there", "unsure"] as const) ?? "unsure";
  const why = oneOf(raw.why, WHYS) ?? undefined;
  return { no, end: end === "moved" && term === undefined ? "unsure" : end, why, term };
}

export function decodeTermMove(raw: unknown): TermMove {
  if (!isRecord(raw)) return { state: "no" };
  const last = decodeLast(raw.last);
  const no = num(raw.no) ?? undefined;
  const seen = str(raw.seen) ?? undefined;
  const state = oneOf(raw.state, ["ready", "busy", "no", "moving"] as const);
  if (state === "ready" && seen !== undefined) return { state, seen, last };
  if (state === "moving" && no !== undefined) return { state, no, last };
  if (state === "busy") return { state, last };
  return { state: "no", why: oneOf(raw.why, WHYS) ?? undefined, last };
}

const moveUrl = (sid: string): string => `${currentDaemonBase()}/api/terms/move/${encodeURIComponent(sid)}`;

/** How `sid` stands. A 404 is a daemon where this is off: it cannot be moved. */
export async function fetchTermMove(sid: string, signal?: AbortSignal): Promise<TermMove> {
  const res = await fetch(moveUrl(sid), {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (res.status === 404) return { state: "no" };
  if (!res.ok) throw await termsError(res);
  return decodeTermMove(await res.json());
}

/** Begin the move. `seen`: what the look said that the person answered. Non-2xx throws `TermsApiError`. */
export async function pressTermMove(sid: string, body: { seen: string } & Pick<LaunchBody, "look" | "own_theme">): Promise<TermMove> {
  const res = await fetch(moveUrl(sid), {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await termsError(res);
  return decodeTermMove(await res.json());
}
