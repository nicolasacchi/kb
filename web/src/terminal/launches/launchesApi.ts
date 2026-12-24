// The SPA client for `/api/term-launches[/{id}]`, the operator's saved
// terminal launches (server side: crates/kb-server/src/terminal/launches.rs).
//
// Same gate as every terminal route: same-origin, the `X-Kb-Intent: terminal`
// header on every call, no token. PATCH and DELETE carry `If-Match: "<rev>"`; a
// stale one is a 412. Names, folders and first prompts travel ONLY in a JSON
// body: never in a URL, a log line or an error message built here.

import { currentDaemonBase } from "../../api/base";
import type { TermLaunch } from "../../api/generated/TermLaunch";
import type { TermLaunchAdd } from "../../api/generated/TermLaunchAdd";
import type { TermLaunchList } from "../../api/generated/TermLaunchList";
import type { TermLaunchPatch } from "../../api/generated/TermLaunchPatch";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { TermLaunch, TermLaunchAdd, TermLaunchList, TermLaunchPatch };

/** The query key; the `term.launches` SSE event invalidates it. */
export const TERM_LAUNCHES_KEY = ["term", "launches"] as const;

const base = (): string => `${currentDaemonBase()}/api/term-launches`;
const itemUrl = (id: string): string => `${base()}/${encodeURIComponent(id)}`;

function headers(extra?: Record<string, string>): Record<string, string> {
  return { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE, ...extra };
}

async function answer(res: Response): Promise<TermLaunchList> {
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as TermLaunchList | null;
  if (list === null || !Array.isArray(list.items) || typeof list.rev !== "number") {
    throw new TermsApiError(502, null, "bad saved launches reply");
  }
  return list;
}

export async function fetchLaunches(signal?: AbortSignal): Promise<TermLaunchList> {
  return answer(await fetch(base(), { headers: headers(), signal }));
}

/** Append one (201 + the whole list). */
export async function addLaunch(launch: TermLaunchAdd): Promise<TermLaunchList> {
  return answer(
    await fetch(base(), {
      method: "POST",
      headers: headers({ "Content-Type": "application/json" }),
      body: JSON.stringify(launch),
    }),
  );
}

/** Change fields of one. `rev` is the revision the caller saw. */
export async function patchLaunch(id: string, patch: TermLaunchPatch, rev: number): Promise<TermLaunchList> {
  return answer(
    await fetch(itemUrl(id), {
      method: "PATCH",
      headers: headers({ "Content-Type": "application/json", "If-Match": `"${rev}"` }),
      body: JSON.stringify(patch),
    }),
  );
}

export async function deleteLaunch(id: string, rev: number): Promise<TermLaunchList> {
  return answer(
    await fetch(itemUrl(id), { method: "DELETE", headers: headers({ "If-Match": `"${rev}"` }) }),
  );
}
