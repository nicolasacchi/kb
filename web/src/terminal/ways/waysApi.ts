// WAYS-BUTTON - the requests of the two actions (docs/http-api.md, `/api/terms/way` and its neighbours). Terminal
// tier: same origin, the intent header, no token. A refusal carries the daemon's own sentence.

import { currentDaemonBase } from "../../api/base";
import type { TermWayPlan } from "../../api/generated/TermWayPlan";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, type LaunchResult } from "../../api/terms";
import type { WayBody } from "../../lib/termLaunch";

/** Not possible now: the message is the reason, and `term` the terminal that has the other way open. */
export class NoWay extends Error {
  readonly term: string | null;
  constructor(words: string, term: string | null) {
    super(words);
    this.name = "NoWay";
    this.term = term;
  }
}

const UNREACHED = "kb did not answer. Press again: it will not happen twice.";

async function refusal(res: Response): Promise<NoWay> {
  const body: unknown = await res.json().catch(() => null);
  const said = typeof body === "object" && body !== null ? (body as { detail?: unknown; term?: unknown }) : {};
  const words = typeof said.detail === "string" && said.detail !== "" ? said.detail : `kb could not do that (${res.status}).`;
  return new NoWay(words, typeof said.term === "string" ? said.term : null);
}

async function ask(path: string, init: RequestInit): Promise<Response> {
  try {
    return await fetch(`${currentDaemonBase()}/api/terms${path}`, {
      ...init,
      headers: { Accept: "application/json", "Content-Type": "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    });
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") throw e;
    throw new NoWay(UNREACHED, null);
  }
}

/** What the two actions would do at `turnId`; null = at the end of the conversation. */
export async function fetchWayPlan(sid: string, turnId: string | null, signal?: AbortSignal): Promise<TermWayPlan> {
  const q = new URLSearchParams({ session_id: sid, ...(turnId === null ? {} : { turn_id: turnId }) });
  const res = await ask(`/way?${q.toString()}`, { signal });
  if (!res.ok) throw await refusal(res);
  return (await res.json()) as TermWayPlan;
}

/** How the last change of the terminal's conversation stands; null when kb changed none. */
export async function fetchWayStep(termId: string, signal?: AbortSignal): Promise<TermWayStep | null> {
  const res = await ask(`/${encodeURIComponent(termId)}/way`, { signal });
  if (res.status === 404) return null;
  if (!res.ok) throw await refusal(res);
  return (await res.json()) as TermWayStep;
}

async function act(termId: string, op: "go-back" | "return", body: object): Promise<TermWayStep> {
  const res = await ask(`/${encodeURIComponent(termId)}/${op}`, { method: "POST", body: JSON.stringify(body) });
  if (!res.ok) throw await refusal(res);
  return (await res.json()) as TermWayStep;
}

/** The terminal starts again just before `turnId`. The same `request` again is the same act. */
export const goBack = (termId: string, sid: string, turnId: string, request: string): Promise<TermWayStep> =>
  act(termId, "go-back", { session_id: sid, turn_id: turnId, request });

/** Open the way `sid` of the conversation in this terminal. */
export const returnTo = (termId: string, sid: string, request: string): Promise<TermWayStep> => act(termId, "return", { session_id: sid, request });

/** Start the terminal of another way. */
export async function openWay(body: WayBody): Promise<LaunchResult> {
  const res = await ask("", { method: "POST", body: JSON.stringify(body) });
  if (!res.ok) throw await refusal(res);
  return (await res.json()) as LaunchResult;
}

/** The id of one press. */
export function pressId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
