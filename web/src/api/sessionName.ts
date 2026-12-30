// The name a person gives a session (server side: crates/kb-server/src/session_names.rs). Kept by kb for the session
// itself, so it stays when the terminal is gone. An empty name takes it back.
//
// The headers of the terminal routes go with the write: where the caller may touch terminals, the session's terminal
// gets the same name.

import type { QueryClient } from "@tanstack/react-query";
import { currentDaemonBase } from "./base";
import type { SessionNameKept } from "./generated/SessionNameKept";
import type { SessionNameWrite } from "./generated/SessionNameWrite";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "./terms";

/** Every read that shows sessions by their name, by the start of its key. The `session.named` event invalidates them. */
export const SESSION_NAME_READS: readonly (readonly string[])[] = [
  ["sessions", "live"],
  ["sessions", "list"],
  ["sessions", "card"],
  ["sessions", "conversation"],
  ["sessions", "by-artifact"],
  ["session"],
  ["changes"],
  ["group-sessions"],
  ["artifact-sessions"],
  ["why"],
  ["terms"],
  ["term", "starts"],
  ["term", "who-used"],
  ["term-launch-sessions"],
  ["search-wide", "reference"],
  ["search-wide", "conversations"],
  ["memories", "recalled-by"],
  ["echoes"],
  ["slate"],
];

async function ask(sid: string, init: RequestInit): Promise<SessionNameKept> {
  const res = await fetch(`${currentDaemonBase()}/api/sessions/${encodeURIComponent(sid)}/name`, init);
  if (!res.ok) throw await termsError(res);
  const kept = (await res.json().catch(() => null)) as SessionNameKept | null;
  if (kept === null || (kept.name !== null && typeof kept.name !== "string")) throw new TermsApiError(502, null, "bad session name reply");
  return kept;
}

/** The name a person gave it, or null. */
export const fetchSessionName = async (sid: string, signal?: AbortSignal): Promise<string | null> =>
  (await ask(sid, { headers: { Accept: "application/json" }, signal })).name;

/** Give it `name`, or with "" its automatic one again; what is on the page follows. Rejects when it was not kept. */
export async function giveSessionName(qc: QueryClient, sid: string, name: string): Promise<void> {
  const body: SessionNameWrite = { name };
  await ask(sid, {
    method: "PUT",
    headers: { Accept: "application/json", "Content-Type": "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    body: JSON.stringify(body),
  });
  // The event says it too, but may be late or lost.
  for (const queryKey of SESSION_NAME_READS) void qc.invalidateQueries({ queryKey });
}
