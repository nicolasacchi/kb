// The client of `/api/term-clones`: a new project from a repository (server side:
// crates/kb-server/src/terminal/clones.rs). Same gate as every terminal route. An address is only ever in a body,
// never in a URL.

import { currentDaemonBase } from "../../api/base";
import type { TermClone } from "../../api/generated/TermClone";
import type { TermCloneLook } from "../../api/generated/TermCloneLook";
import type { TermClones } from "../../api/generated/TermClones";
import type { TermFirstMessage } from "../../api/generated/TermFirstMessage";
import type { TermRepo } from "../../api/generated/TermRepo";
import type { TermRepos } from "../../api/generated/TermRepos";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError, type LaunchBody } from "../../api/terms";

export type { TermClone, TermCloneLook, TermRepo, TermRepos };

const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

/** `body` absent: a read. */
async function ask<T>(path: string, isIt: (answer: T) => boolean, body?: unknown, signal?: AbortSignal): Promise<T> {
  const res = await fetch(`${currentDaemonBase()}/api/${path}`, {
    ...(body === undefined ? {} : { method: "POST", body: JSON.stringify(body) }),
    headers: body === undefined ? HEADERS : { ...HEADERS, "Content-Type": "application/json" },
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const answer = (await res.json().catch(() => null)) as T | null;
  if (answer === null || !isIt(answer)) throw new TermsApiError(502, null, "bad reply about a repository");
  return answer;
}

export interface LookAsk {
  address: string;
  parent: string;
  /** Absent: the repository's own. */
  name?: string;
}
export const lookAt = (look: LookAsk, signal?: AbortSignal): Promise<TermCloneLook> =>
  ask<TermCloneLook>("term-clones/look", (a) => typeof a.state === "string", look, signal);

export const fetchMine = (signal?: AbortSignal): Promise<TermRepos> => ask<TermRepos>("term-clones/mine", (a) => Array.isArray(a.repos), undefined, signal);

export const fetchClones = async (signal?: AbortSignal): Promise<TermClone[]> =>
  (await ask<TermClones>("term-clones", (a) => Array.isArray(a.clones), undefined, signal)).clones;

const isClone = (a: TermClone): boolean => typeof a.key === "string" && typeof a.state === "string";

export interface CloneAsk {
  address: string;
  parent: string;
  name: string;
  latest: boolean;
  modules: boolean;
  /** How its session starts; the folder is the clone's. */
  launch: Omit<LaunchBody, "cwd">;
  message?: string;
}
/** One press is one `key`: asked for again with the same one, it is the same clone. */
export const beginClone = (key: string, clone: CloneAsk, signal?: AbortSignal): Promise<TermClone> =>
  ask<TermClone>("term-clones", isClone, { key, ...clone }, signal);

export type CloneAct = { do: "stop" } | { do: "seen" } | { do: "start" } | { do: "again"; new_key: string; latest: boolean };
/** The clone as it is then; for `again` the new one. */
export const actOnClone = (key: string, act: CloneAct): Promise<TermClone> => ask<TermClone>(`term-clones/${encodeURIComponent(key)}`, isClone, act);

/** The message that was given before the terminal could start; `take`: this page writes it now, and no other. */
export const firstMessage = async (termId: string, page: string, take: boolean, signal?: AbortSignal): Promise<string | undefined> =>
  (await ask<TermFirstMessage>(`terms/${encodeURIComponent(termId)}/first-message`, () => true, { page, take }, signal)).text;
