// SEARCH - the SPA client of the two searches of the Terminals page, for one text: `POST
// /api/terms/search` in the screens and the scroll-back of every terminal, `POST
// /api/terms/search/past` in the captured conversations.
//
// Terminal-tier POSTs, sent the way the drive calls are (`terminal/phone/driveApi.ts`): the intent
// header, same origin, no token, and a non-2xx answer as a `DriveError` with its problem type. The
// text travels in the body only. Neither it nor an answer enters TanStack Query or storage: they
// are what a terminal shows and what was said in one.

import { driveError } from "../terminal/phone/driveApi";
import { currentDaemonBase } from "./base";
import type { TermSearchPastReply } from "./generated/TermSearchPastReply";
import type { TermSearchReply } from "./generated/TermSearchReply";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

/** The shortest and the longest text, in characters (the server checks it again). */
export const SEARCH_TEXT_MIN = 2;
export const SEARCH_TEXT_MAX = 200;

async function ask<T>(path: string, text: string, signal: AbortSignal): Promise<T> {
  const res = await fetch(`${currentDaemonBase()}${path}`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify({ text }),
    signal,
  });
  if (!res.ok) throw await driveError(res);
  return (await res.json()) as T;
}

/** Throws `DriveError`: 409 while another search runs, or from a runner too old to know the request. */
export const searchTerms = (text: string, signal: AbortSignal): Promise<TermSearchReply> =>
  ask("/api/terms/search", text, signal);

/** Throws `DriveError`: 404 from a daemon too old to have it. */
export const searchPast = (text: string, signal: AbortSignal): Promise<TermSearchPastReply> =>
  ask("/api/terms/search/past", text, signal);
