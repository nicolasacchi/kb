// The client of `/api/term-rules`, the operator's rules for new sessions (server side:
// crates/kb-server/src/terminal/rules.rs). Same gate as every terminal route. The texts travel only in a JSON body.

import { currentDaemonBase } from "../../api/base";
import type { TermRules } from "../../api/generated/TermRules";
import type { TermRulesWrite } from "../../api/generated/TermRulesWrite";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { TermRules };

export const TERM_RULES_KEY = ["term", "rules"] as const;
export const termMainKey = (cwd: string) => ["term", "rules-main", cwd] as const;

const url = (): string => `${currentDaemonBase()}/api/term-rules`;
const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

async function answer(res: Response): Promise<TermRules> {
  if (!res.ok) throw await termsError(res);
  const v = (await res.json().catch(() => null)) as Partial<TermRules> | null;
  if (v === null || typeof v.rev !== "number" || typeof v.everywhere !== "string" || !Array.isArray(v.projects)) {
    throw new TermsApiError(502, null, "bad rules reply");
  }
  return v as TermRules;
}

export async function fetchRules(signal?: AbortSignal): Promise<TermRules> {
  return answer(await fetch(url(), { headers: HEADERS, signal }));
}

/** The main folder of the repository `cwd` is in; null in none, and when the host cannot say. */
export async function fetchMain(cwd: string, signal?: AbortSignal): Promise<string | null> {
  const { main } = await answer(await fetch(`${url()}?cwd=${encodeURIComponent(cwd)}`, { headers: HEADERS, signal }));
  return typeof main === "string" && main.startsWith("/") ? main : null;
}

/** Write one text; an empty one takes the rules away. `rev` is the revision the caller saw. */
export async function putRules(write: TermRulesWrite, rev: number): Promise<TermRules> {
  const headers = { ...HEADERS, "Content-Type": "application/json", "If-Match": `"${rev}"` };
  return answer(await fetch(url(), { method: "PUT", headers, body: JSON.stringify(write) }));
}
