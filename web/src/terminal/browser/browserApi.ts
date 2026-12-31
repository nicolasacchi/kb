// The browser of a terminal, asked from the page: `/api/terms/{id}/browser…` (docs/kb-term.md "The shared browser").
//
// Sent the way the other terminal calls are: the intent header, same origin, no token, a refusal as a `DriveError`.
// The address of the page and what is typed never enter TanStack Query, storage or a console line.

import { currentDaemonBase } from "../../api/base";
import type { TermBrowserDone } from "../../api/generated/TermBrowserDone";
import type { TermBrowserGive } from "../../api/generated/TermBrowserGive";
import type { TermBrowserGiven } from "../../api/generated/TermBrowserGiven";
import type { TermBrowserInput } from "../../api/generated/TermBrowserInput";
import type { TermBrowserKeep } from "../../api/generated/TermBrowserKeep";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import type { TermBrowserTake } from "../../api/generated/TermBrowserTake";
import type { TermBrowserTaken } from "../../api/generated/TermBrowserTaken";
import { AUTH_EXPIRED_TYPE, TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import { DriveError } from "../phone/driveError";
import { driveError, url } from "../phone/driveApi";

/** Longer than the 20 s in which the daemon answers. */
export const ANSWER_MS = 25_000;

async function call<T>(termId: string, op: string, init: RequestInit, signal?: AbortSignal): Promise<T> {
  const stop = AbortSignal.timeout(ANSWER_MS);
  const res = await fetch(url(termId, op === "" ? "browser" : `browser/${op}`), {
    ...init,
    headers: {
      Accept: "application/json",
      ...(init.body === undefined ? {} : { "Content-Type": "application/json" }),
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    cache: "no-store",
    // A sign-in page in front of kb is not followed: it would read as no connection.
    redirect: "manual",
    signal: signal === undefined ? stop : AbortSignal.any([signal, stop]),
  });
  if (res.type === "opaqueredirect") throw new DriveError(401, AUTH_EXPIRED_TYPE, "You are signed out. Load this page again.");
  if (!res.ok) throw await driveError(res);
  return (await res.json()) as T;
}

const post = <T>(termId: string, op: string, body?: object, signal?: AbortSignal): Promise<T> =>
  call<T>(termId, op, { method: "POST", ...(body === undefined ? {} : { body: JSON.stringify(body) }) }, signal);

export const readBrowser = (termId: string, signal?: AbortSignal): Promise<TermBrowserStatus> => call(termId, "", {}, signal);
export const takeBrowser = (termId: string, body: TermBrowserTake): Promise<TermBrowserTaken> => post(termId, "take", body);
export const giveBrowser = (termId: string, body: TermBrowserGive): Promise<TermBrowserGiven> => post(termId, "give", body);
export const sendInput = (termId: string, body: TermBrowserInput, signal?: AbortSignal): Promise<TermBrowserDone> => post(termId, "input", body, signal);
export const keepLogins = (termId: string, body: TermBrowserKeep): Promise<TermBrowserStatus> => post(termId, "keep", body);
export const forgetBrowser = (termId: string): Promise<TermBrowserStatus> => post(termId, "forget");
export const browserTicket = async (termId: string, signal?: AbortSignal): Promise<string> => (await post<{ ticket: string }>(termId, "ticket", undefined, signal)).ticket;

/** The address of the socket. `w` and `h`: the room for the picture, in device pixels. */
export function browserWsUrl(termId: string, ticket: string, w: number, h: number): string {
  const at = new URL(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/browser/ws`, window.location.origin);
  at.protocol = at.protocol === "https:" ? "wss:" : "ws:";
  at.search = new URLSearchParams({ ticket, w: String(w), h: String(h) }).toString();
  return at.href;
}

const PREFIX = "urn:kb:errors:terminal-";

/** The code of a refusal (`browser-not-driving`, …), or null: no answer, or an answer that is no refusal of ours. */
export function refusalOf(e: unknown): string | null {
  return e instanceof DriveError && e.type?.startsWith(PREFIX) === true ? e.type.slice(PREFIX.length) : null;
}

/** The sentence for the person. */
export function sentenceOf(e: unknown): string {
  return e instanceof DriveError && e.detail !== "" ? e.detail : "kb did not answer. Try again.";
}
