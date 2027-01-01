// What the page Search asks besides `GET /api/search`: past conversations, posts on boards, and what a pasted text is.
// They are reads that carry the words in the body, because a proxy writes whole addresses to its log. For the same
// reason an error here names the question and the status, never the words.

import { currentDaemonBase } from "./base";
import { fetchDoc } from "./client";
import type { LookupAllRequest } from "./generated/LookupAllRequest";
import type { LookupAllResponse } from "./generated/LookupAllResponse";
import type { OtherEndReply } from "./generated/OtherEndReply";
import type { OtherEndRequest } from "./generated/OtherEndRequest";
import type { ProjectOut } from "./generated/ProjectOut";
import type { SearchWordsReply } from "./generated/SearchWordsReply";
import type { SearchWordsRequest } from "./generated/SearchWordsRequest";
import type { SessionsFindReply } from "./generated/SessionsFindReply";
import type { SessionsFindRequest } from "./generated/SessionsFindRequest";
import type { SessionsProjectsResponse } from "./generated/SessionsProjectsResponse";
import type { SlatesSearchRequest } from "./generated/SlatesSearchRequest";
import type { SlatesSearchResponse } from "./generated/SlatesSearchResponse";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

async function ask<T>(what: string, path: string, body: object, signal?: AbortSignal, headers: Record<string, string> = {}): Promise<T> {
  const r = await fetch(`${currentDaemonBase()}${path}`, {
    method: "POST",
    headers: { Accept: "application/json", "Content-Type": "application/json", ...headers },
    body: JSON.stringify(body),
    signal,
  });
  if (!r.ok) throw new Error(`${what}: ${r.status}`);
  return (await r.json()) as T;
}

/** The past conversations that hold the words, each with its lines, and those about the same thing. */
export const findConversations = (q: SessionsFindRequest, signal?: AbortSignal): Promise<SessionsFindReply> =>
  ask("search in conversations", "/api/sessions/find", q, signal);

/** The session at the other end of a message between two sessions; null when kb does not know it surely. */
export const findOtherEnd = (q: OtherEndRequest, signal?: AbortSignal): Promise<OtherEndReply> =>
  ask("other end of a message", "/api/sessions/other-end", q, signal);

/** The posts of every board, archives too. */
export const findPosts = (q: SlatesSearchRequest, signal?: AbortSignal): Promise<SlatesSearchResponse> =>
  ask("search on boards", "/api/slates-search", q, signal);

/** After a search that found nothing or almost nothing: which word is nowhere, and what could be meant. */
export const askAboutWords = (q: SearchWordsRequest, signal?: AbortSignal): Promise<SearchWordsReply> =>
  ask("words of a search", "/api/search/words", q, signal);

/**
 * What a pasted text is. `admitted`: the caller may use terminals; only then is it asked whether one is open.
 * `paths`: where each document that was found lies in its corpus, by `<corpus>/<id>`, because a page address has the
 * path and the answer has the id. A document whose path could not be read is not in it.
 */
export async function lookUp(
  text: string,
  admitted: boolean,
  signal?: AbortSignal,
): Promise<{ answer: LookupAllResponse; paths: Record<string, string> }> {
  const q: LookupAllRequest = { text };
  const answer = await ask<LookupAllResponse>(
    "look-up",
    "/api/lookup",
    q,
    signal,
    admitted ? { [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE } : {},
  );
  const docs = answer.hits.filter((h) => h.kb !== undefined && (h.kind === "document" || h.kind === "memory"));
  const read = await Promise.allSettled(docs.map((h) => fetchDoc(h.kb as string, h.id, signal)));
  const paths: Record<string, string> = {};
  read.forEach((r, i) => {
    if (r.status === "fulfilled") paths[`${docs[i].kb}/${docs[i].id}`] = r.value.source_relative;
  });
  return { answer, paths };
}

/** The projects that past conversations belong to, the last used first. */
export async function fetchTalkProjects(signal?: AbortSignal): Promise<ProjectOut[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/projects`, { headers: { Accept: "application/json" }, signal });
  if (!r.ok) throw new Error(`projects: ${r.status}`);
  const body = (await r.json()) as SessionsProjectsResponse;
  return [...body.projects].sort((a, b) => b.latest - a.latest);
}
