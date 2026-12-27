// The queue of heavy jobs (`kb-term turn` on the host): `GET /api/terms/turns` and
// `POST /api/terms/turns/{id}` (terminal tier). The shapes are the daemon's generated types; the
// decoder is total, so a body of another daemon version never throws.

import { currentDaemonBase } from "../../api/base";
import { decodeRows, isRecord, num, oneOf, str } from "../../api/decode";
import type { TermTurn } from "../../api/generated/TermTurn";
import type { TermTurnAct } from "../../api/generated/TermTurnAct";
import type { TermTurns } from "../../api/generated/TermTurns";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";
import { ERR_RUNNER_TOO_OLD } from "../files/filesApi";

export const TERM_TURNS_KEY = ["term", "turns"] as const;

const HEADERS: Record<string, string> = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

function decodeTurn(raw: unknown): TermTurn | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  const name = str(raw.name);
  const since_unix = num(raw.since_unix);
  if (id === null || name === null || since_unix === null) return null;
  return {
    id,
    name,
    folder: str(raw.folder) ?? "",
    term_id: str(raw.term_id),
    state: oneOf(raw.state, ["waiting", "running"] as const) ?? "waiting",
    since_unix,
    stopping: raw.stopping === true,
  };
}

/** The reply decoded; null when the body is not one. */
export function decodeTurns(raw: unknown): TermTurns | null {
  return isRecord(raw) && Array.isArray(raw.turns) ? { turns: decodeRows(raw.turns, decodeTurn).ok } : null;
}

export const isTooOld = (e: unknown): boolean => e instanceof TermsApiError && e.type === ERR_RUNNER_TOO_OLD;

/** Null when there is no such queue here: an older daemon or runner, or the terminal tier is off. */
export async function fetchTurns(signal?: AbortSignal): Promise<TermTurns | null> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/turns`, { headers: HEADERS, signal });
  if (res.status === 404) return null;
  if (!res.ok) {
    const e = await termsError(res);
    if (isTooOld(e)) return null;
    throw e;
  }
  return decodeTurns(await res.json());
}

/** Let the waiting job `id` go first, or end a job. Answers the queue as it is then. */
export async function actOnTurn(id: string, act: TermTurnAct): Promise<TermTurns | null> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/turns/${encodeURIComponent(id)}`, {
    method: "POST",
    headers: { ...HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify({ act }),
  });
  if (!res.ok) throw await termsError(res);
  return decodeTurns(await res.json());
}
