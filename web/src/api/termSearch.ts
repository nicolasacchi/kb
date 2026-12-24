// SEARCH - the SPA client of `POST /api/terms/search`: one text, looked for in the screens and the
// scroll-back of every terminal.
//
// A terminal-tier POST, sent the way the drive calls are (`terminal/phone/driveApi.ts`): the intent
// header, same origin, no token, and a non-2xx answer as a `DriveError` with its problem type. The
// text travels in the body only. Neither it nor the answer enters TanStack Query or storage: both
// are what a terminal shows.

import { driveError } from "../terminal/phone/driveApi";
import { currentDaemonBase } from "./base";
import type { TermSearchReply } from "./generated/TermSearchReply";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

/** The shortest and the longest text, in characters (the server checks it again). */
export const SEARCH_TEXT_MIN = 2;
export const SEARCH_TEXT_MAX = 200;

/** Throws `DriveError`: 409 while another search runs, or from a runner too old to know the request. */
export async function searchTerms(text: string, signal: AbortSignal): Promise<TermSearchReply> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/search`, {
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
  return (await res.json()) as TermSearchReply;
}
