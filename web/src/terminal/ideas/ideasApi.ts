// The client of `/api/ideas…`, what was proposed for each project (server side:
// crates/kb-server/src/terminal/ideas.rs). `start`, `line` and `queue` are of the terminal tier: same-origin with the
// intent header.

import { currentDaemonBase } from "../../api/base";
import type { IdeaAdd } from "../../api/generated/IdeaAdd";
import type { IdeaHours } from "../../api/generated/IdeaHours";
import type { IdeaList } from "../../api/generated/IdeaList";
import type { IdeaQueue } from "../../api/generated/IdeaQueue";
import type { IdeaQueueSet } from "../../api/generated/IdeaQueueSet";
import type { IdeaStart } from "../../api/generated/IdeaStart";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { IdeaAdd, IdeaHours, IdeaList, IdeaQueue, IdeaQueueSet, ProjectIdea };

/** The query key; the `ideas.changed` SSE event invalidates it. */
export const IDEAS_KEY = ["ideas"] as const;

const url = (path = ""): string => `${currentDaemonBase()}/api/ideas${path}`;
const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

async function put(method: string, path: string, body: unknown): Promise<Response> {
  const headers = { ...HEADERS, "Content-Type": "application/json" };
  const res = await fetch(url(path), { method, headers, body: JSON.stringify(body) });
  if (!res.ok) throw await termsError(res);
  return res;
}
const send = async (method: string, path: string, body: unknown): Promise<ProjectIdea> => (await (await put(method, path, body)).json()) as ProjectIdea;

export async function fetchIdeas(signal?: AbortSignal): Promise<IdeaList> {
  const res = await fetch(url(), { headers: HEADERS, signal });
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as Partial<IdeaList> | null;
  if (list === null || !Array.isArray(list.ideas)) throw new TermsApiError(502, null, "bad ideas reply");
  return list as IdeaList;
}

export const addIdea = (idea: IdeaAdd): Promise<ProjectIdea> => send("POST", "", idea);
export const closeIdea = (id: string, done: boolean): Promise<ProjectIdea> => send("PATCH", `/${id}`, { state: done ? "done" : "open" });
/** In a new session of `harness`, or with `term` in one that runs. */
export const startIdea = (id: string, how: IdeaStart): Promise<ProjectIdea> => send("POST", `/${id}/start`, how);

/** kb starts it by itself when its turn comes: behind the others, or before them. */
export const intoLine = (id: string, first = false): Promise<ProjectIdea> => send("PUT", `/${id}/line`, first ? { first } : {});
export const setQueue = async (how: IdeaQueueSet): Promise<void> => void (await put("PUT", "/queue", how));

async function remove(path: string): Promise<void> {
  const res = await fetch(url(path), { method: "DELETE", headers: HEADERS });
  // Somebody else took it off already.
  if (!res.ok && res.status !== 404) throw await termsError(res);
}
export const outOfLine = (id: string): Promise<void> => remove(`/${id}/line`);
export const dropIdea = (id: string): Promise<void> => remove(`/${id}`);
