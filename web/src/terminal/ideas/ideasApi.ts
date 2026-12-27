// The client of `/api/ideas[/{id}[/start]]`, what was proposed for each project (server side:
// crates/kb-server/src/terminal/ideas.rs). `start` is of the terminal tier: same-origin with the intent header.

import { currentDaemonBase } from "../../api/base";
import type { IdeaAdd } from "../../api/generated/IdeaAdd";
import type { IdeaList } from "../../api/generated/IdeaList";
import type { IdeaStart } from "../../api/generated/IdeaStart";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export type { IdeaAdd, ProjectIdea };

/** The query key; the `ideas.changed` SSE event invalidates it. */
export const IDEAS_KEY = ["ideas"] as const;

const url = (path = ""): string => `${currentDaemonBase()}/api/ideas${path}`;
const HEADERS = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

async function send(method: string, path: string, body: unknown): Promise<ProjectIdea> {
  const headers = { ...HEADERS, "Content-Type": "application/json" };
  const res = await fetch(url(path), { method, headers, body: JSON.stringify(body) });
  if (!res.ok) throw await termsError(res);
  return (await res.json()) as ProjectIdea;
}

export async function fetchIdeas(signal?: AbortSignal): Promise<readonly ProjectIdea[]> {
  const res = await fetch(url(), { headers: HEADERS, signal });
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as Partial<IdeaList> | null;
  if (list === null || !Array.isArray(list.ideas)) throw new TermsApiError(502, null, "bad ideas reply");
  return list.ideas;
}

export const addIdea = (idea: IdeaAdd): Promise<ProjectIdea> => send("POST", "", idea);
export const closeIdea = (id: string, done: boolean): Promise<ProjectIdea> => send("PATCH", `/${id}`, { state: done ? "done" : "open" });
/** In a new session of `harness`, or with `term` in one that runs. */
export const startIdea = (id: string, how: IdeaStart): Promise<ProjectIdea> => send("POST", `/${id}/start`, how);

export async function dropIdea(id: string): Promise<void> {
  const res = await fetch(url(`/${id}`), { method: "DELETE", headers: HEADERS });
  // Somebody else took it off already.
  if (!res.ok && res.status !== 404) throw await termsError(res);
}
