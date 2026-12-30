// The SPA client for `GET /api/term-starts`: the projects the operator works on,
// each with what a new session there usually is (server side:
// crates/kb-server/src/terminal/starts.rs).
//
// Same gate as every terminal route: same-origin, the `X-Kb-Intent: terminal`
// header, no token. A daemon from before the route answers 404.

import { currentDaemonBase } from "../../api/base";
import type { TermStartLast } from "../../api/generated/TermStartLast";
import type { TermStartProject } from "../../api/generated/TermStartProject";
import type { TermStarts } from "../../api/generated/TermStarts";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { TermStartLast, TermStartProject, TermStarts };

export const TERM_STARTS_KEY = ["term", "starts"] as const;

export async function fetchStarts(signal?: AbortSignal): Promise<TermStarts> {
  const res = await fetch(`${currentDaemonBase()}/api/term-starts`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json().catch(() => null)) as TermStarts | null;
  if (body === null || !Array.isArray(body.projects) || typeof body.models !== "object" || body.models === null) {
    throw new TermsApiError(502, null, "bad starts reply");
  }
  return body;
}
