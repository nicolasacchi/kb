// KEEPPLANS: "Keep in kb" for a document that a session left in its folder:
// `POST /api/terms/files/keep` (`crates/kb-server/src/terminal/keep_left.rs`).
// It names the session, which may have no terminal any more. The same gate as
// every terminal route: same origin, the intent header, only on a press.
import type { KeptCopy } from "./generated/KeptCopy";
import { currentDaemonBase } from "./base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "./terms";

/** Keep `path` (as the card of the session lists it). A refusal throws `TermsApiError`. */
export async function keepLeft(sessionId: string, path: string): Promise<KeptCopy> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/files/keep`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify({ session_id: sessionId, path }),
  });
  if (!res.ok) throw await termsError(res);
  return (await res.json()) as KeptCopy;
}

const WORDS: Readonly<Record<string, string>> = {
  "terminal-keep-secret": "Not kept: there seems to be a password or a key in it.",
  "terminal-not-found": "This file is no longer in the folder.",
  "terminal-files-not-configured": "Not kept: kb has no place for files yet.",
  "terminal-upload-quota": "Not kept: kb has no room for more files.",
  "terminal-runner-unavailable": "The terminal service does not answer. Try again in a moment.",
  "terminal-runner-too-old": "The terminal service on this computer is too old for this. Update it first.",
  "payload-too-large": "Not kept: the file is larger than 8 MB.",
};

/** Why it was not kept, in one plain line. */
export function keepLeftWords(e: unknown): string {
  if (!(e instanceof TermsApiError)) return "Not kept: kb does not answer. Try again in a moment.";
  const known = WORDS[(e.type ?? "").replace("urn:kb:errors:", "")];
  if (known) return known;
  if (e.status === 401) return "Not kept: sign in again.";
  if (e.status === 403) return "Not kept: kb may not read this file.";
  if (e.status === 409) return "The file is being written. Try again in a moment.";
  return "Not kept: kb could not read or store this file.";
}
