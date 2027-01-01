// RAILKNOW — THROWING readers for the Knowledge tab. They hit the same routes
// as the `jsonOrEmpty` readers in api/sessions.ts (which turn every failure
// into an empty list and so cannot give per-lane error isolation) and reuse
// the same generated wire types. 404 = kb knows nothing of the session yet.

import { currentDaemonBase } from "../../../api/base";
import { fetchRecall } from "../../../api/client";
import type { KbSummary } from "../../../api/generated/KbSummary";
import type { RecallResponse } from "../../../api/generated/RecallResponse";
import type { SessionMemoriesResponse } from "../../../api/generated/SessionMemoriesResponse";
import type { SessionRecallsResponse } from "../../../api/generated/SessionRecallsResponse";
import { projectCorpus } from "./knowledgeWrite";

export class KnowledgeHttpError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "KnowledgeHttpError";
    this.status = status;
  }
}

export type Lane<T> = { kind: "ok"; data: T } | { kind: "not-captured" };

async function getLane<T>(path: string, signal?: AbortSignal): Promise<Lane<T>> {
  const r = await fetch(`${currentDaemonBase()}${path}`, {
    headers: { Accept: "application/json" },
    signal,
  });
  if (r.status === 404) return { kind: "not-captured" };
  if (!r.ok) throw new KnowledgeHttpError(r.status, `${r.status} ${r.statusText}`.trim());
  let body: unknown;
  try {
    body = await r.json();
  } catch {
    throw new KnowledgeHttpError(r.status, "Unreadable response");
  }
  if (body === null || typeof body !== "object") throw new KnowledgeHttpError(r.status, "Unreadable response");
  return { kind: "ok", data: body as T };
}

const sidPath = (sid: string, leaf: string) => `/api/sessions/${encodeURIComponent(sid)}/${leaf}`;

export const fetchKnowledgeRecalls = (sid: string, signal?: AbortSignal) =>
  getLane<SessionRecallsResponse>(sidPath(sid, "recalls"), signal);
export const fetchKnowledgeMemories = (sid: string, signal?: AbortSignal) =>
  getLane<SessionMemoriesResponse>(sidPath(sid, "memories"), signal);

/** What a search for this project sends, as `kb recall` does for its agents. */
export interface FindScope {
  project?: string;
  visibleTo?: string;
  here?: string;
}

const SESSIONS = "memory-session";

/**
 * The filters that make the answer what an agent of this project would be given: its own corpus and the shared
 * memories, without those linked to other projects only. `kbs` null: the list could not be read. `every`: each
 * project's memories; what is set aside here is still marked. The CLI has the same rule (`confirm_derived_project`).
 */
export function findScope(kbs: readonly KbSummary[] | null, slug: string | null, every: boolean): FindScope {
  if (slug === null) return {};
  if (every) return { here: slug };
  const corpus = (kbs === null ? undefined : projectCorpus(kbs, slug)) ?? `memory-${slug}`;
  const declared = (kbs ?? []).some((k) => k.default_search_category === SESSIONS);
  const shared = (kbs ?? []).some((k) => k.memory_scope === "global" && !(declared ? k.default_search_category === SESSIONS : k.name === "sessions"));
  // Nobody answers to that name and nothing is shared: a filter would read nothing at all.
  if (kbs !== null && !shared && !kbs.some((k) => k.name === corpus)) return { here: slug };
  return { project: corpus, visibleTo: `${slug},${corpus}`, here: slug };
}

/** So many are asked for. */
export const FIND_LIMIT = 20;

/**
 * The search of the field. What is set aside is found too, and marked. It never names the session: kb would take his
 * search for something it gave to the agent.
 */
export function findMemories(q: string, scope: FindScope, signal?: AbortSignal): Promise<RecallResponse> {
  return fetchRecall({ q, scope: "all", limit: FIND_LIMIT, withSetAside: true, ...scope }, signal);
}
