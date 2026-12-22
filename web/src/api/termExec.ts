// EXEC - the SPA client of `POST /api/terms/{id}/exec`: run ONE command line on the terminal's
// host, in the terminal's launch folder, outside the agent, and get its output back.
//
// A terminal-tier mutation, sent the way the drive calls are (`terminal/phone/driveApi.ts`): the
// intent header, same origin, no token, and a non-2xx answer as a `DriveError` carrying the problem
// type. No viewer rides along: the route takes exactly the fields below. Nothing here retries, and
// the reply never enters TanStack Query.

import { driveError, url } from "../terminal/phone/driveApi";
import type { TermExecReply } from "./generated/TermExecReply";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

/** The shells the route starts. */
export type TermExecShell = "sh" | "bash" | "zsh";

/** The 404 problem type of a daemon whose `[terminal] exec` is off. */
export const TERM_EXEC_DISABLED_TYPE = "urn:kb:errors:terminal-exec-disabled";

export interface TermExecRequest {
  /** One line, at most 2000 bytes, no control character except tab (the server checks it again). */
  command: string;
  shell: TermExecShell;
  /** Omitted = the server's default. */
  timeoutSecs?: number;
}

/**
 * `POST …/exec`. Resolves with the reply for every outcome the route answers 200 with, a refused
 * run (`busy`, `shell-not-found`, `runner-too-old`) included. Throws `DriveError` on a non-2xx
 * answer: 400 for a refused command or shell, 404 with `TERM_EXEC_DISABLED_TYPE` when the feature is
 * off, and the terminal gate's refusals.
 */
export async function termExec(termId: string, req: TermExecRequest): Promise<TermExecReply> {
  const body: { command: string; shell: TermExecShell; timeout_secs?: number } = { command: req.command, shell: req.shell };
  if (req.timeoutSecs !== undefined) body.timeout_secs = req.timeoutSecs;
  const res = await fetch(url(termId, "exec"), {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await driveError(res);
  return (await res.json()) as TermExecReply;
}
