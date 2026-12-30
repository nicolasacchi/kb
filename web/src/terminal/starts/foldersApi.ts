// The SPA client for `POST /api/term-folders`: the host makes the folder of a new
// project (server side: crates/kb-server/src/terminal/folders.rs). Same gate as
// every terminal mutation. A folder that is there already is an answer, not an
// error (`created: false`), and nothing in it was touched.

import { currentDaemonBase } from "../../api/base";
import type { TermFolder } from "../../api/generated/TermFolder";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";
import { launchRefusal } from "../launches/startTerminal";

export type { TermFolder };

const TOO_OLD = "The terminal service must be updated before kb can make a folder. You can use a folder that is there.";

export async function makeFolder(parent: string, name: string, git: boolean, signal?: AbortSignal): Promise<TermFolder> {
  const res = await fetch(`${currentDaemonBase()}/api/term-folders`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify({ parent, name, git }),
    signal,
  });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json().catch(() => null)) as TermFolder | null;
  if (body === null || typeof body.path !== "string" || typeof body.created !== "boolean") {
    throw new TermsApiError(502, null, "bad folder reply");
  }
  return body;
}

/** Whether it was refused for the folder it goes in. */
export const placeRefused = (e: unknown): boolean =>
  e instanceof TermsApiError && (e.type === "urn:kb:errors:terminal-not-found" || e.type === "urn:kb:errors:terminal-denied");

/** Why no folder was made, in plain words. */
export function folderRefusal(e: unknown): string {
  if (e instanceof TermsApiError) {
    switch (e.type) {
      case "urn:kb:errors:terminal-runner-too-old":
        return TOO_OLD;
      case "urn:kb:errors:terminal-not-found":
        return "The folder it goes in is not there.";
      case "urn:kb:errors:terminal-denied":
        return "kb may not make a folder there.";
      case "urn:kb:errors:terminal-not-a-file":
        return "Something else with this name is there already. Choose another name.";
    }
    // A daemon from before the route.
    if (e.status === 404 || e.status === 405) return "kb must be updated before it can make a folder.";
  }
  return launchRefusal(e);
}
