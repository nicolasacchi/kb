// The words of a separate copy: what the form says before one is made, why one was not, and what the agent is told
// in the first message. Pure.

import { TermsApiError } from "../../api/terms";
import type { TermRow } from "../../api/terms";
import { launchRefusal } from "../launches/startTerminal";
import { CopyFailed, isNoAnswer, type TermCopyPlan, type TermOwnCopy } from "./copyApi";

export const TICK = "Work in a separate copy";
export const STAYS = "The copy stays until you ask a session to clear it.";
export const TOO_OLD = "To work in a separate copy, update kb-term on the host.";
export const MAKING = "Making the copy…";
export const MAKING_LONG = "Making the copy. On a slow disk this can take some minutes. The session starts when it is ready.";
export const TRUST = "Claude Code may first ask whether you trust this project. Your first message waits for your answer.";
export const BUSY = "Another session is working here.";

const from = (branch: string | undefined): string => (branch === undefined ? "from the project as it is now" : `from ${branch} as it is now`);

/** "New copy login-page, from main as it is now." */
export function planLine(plan: TermCopyPlan): string {
  return `New copy${plan.name === undefined ? "" : ` ${plan.name}`}, ${from(plan.from)}.`;
}

/** What stays behind of the main folder, asked from `cwd`; null when nothing does. A number that is not known is said to be. */
export function leftBehind(plan: TermCopyPlan, cwd: string): string | null {
  if (plan.changed === 0) return null;
  if (plan.changed === undefined) return "Changes that are not committed will not be in the copy.";
  const here = plan.main === undefined || `${cwd}/`.startsWith(`${plan.main}/`);
  return `${plan.changed} changed ${plan.changed === 1 ? "file" : "files"} ${here ? "here" : "in the main folder"} will not be in the copy.`;
}

/** A terminal that runs in the project whose main folder is `main`, in whichever copy. */
export const worksIn = (main: string, terms: readonly TermRow[]): boolean =>
  terms.some((t) => !t.stale && !t.pane_dead && t.ended == null && (t.place?.main ?? t.cwd) === main);

const WHY: Readonly<Record<string, string>> = {
  "not-possible": "No separate copy can be made of this project.",
  blocked: "The copy was not made: the folder .worktrees beside the project is a link or a file.",
  denied: "The copy was not made: kb may not write in the folder beside the project.",
  full: "The copy was not made: the disk is full.",
  slow: "The copy was not finished: it took too long.",
  stopped: "The copy was not finished: the terminal service was stopped meanwhile.",
};
const NOTHING = "No session was started.";

/** Why there is no copy, in plain words, with what was left of it. */
export function copyRefusal(e: unknown): string {
  if (e instanceof CopyFailed) {
    const why = WHY[e.copy.why ?? ""] ?? "The copy was not made: git gave an error.";
    const left = e.copy.folder === undefined ? "" : ` What there is of it was left in ${e.copy.folder}.`;
    return `${why}${left} ${NOTHING}`;
  }
  if (e instanceof TermsApiError) {
    if (e.type === "urn:kb:errors:terminal-runner-too-old") return `${TOO_OLD} ${NOTHING}`;
    if (e.type === null && (e.status === 404 || e.status === 405)) return `kb must be updated before it can make a copy. ${NOTHING}`;
  }
  // Pressed again, it is the same copy.
  if (isNoAnswer(e)) return `No answer came, so it is not known whether the copy is there. ${NOTHING} You can press the button again: that makes no second copy.`;
  return `${launchRefusal(e).replace(/\.$/, "")}. ${NOTHING}`;
}

/** What the agent has to know of its folder, in one line. */
export function copyNote(copy: TermOwnCopy): string {
  const branch = copy.branch === undefined ? "a new branch" : `the new branch ${copy.branch}`;
  const notes = copy.local_notes ? " Only CLAUDE.local.md came along." : "";
  return (
    `(You work in a separate copy of this project, on ${branch}. Files that git ignores were not copied, such as installed packages and .env files.${notes} Changes in the main folder that are not committed are not here either.` +
    " Install here what you need. Ports and databases are shared with the main folder and the other copies.)"
  );
}

/** His own words first. */
export const withNote = (text: string, copy: TermOwnCopy): string => (text.trim() === "" ? copyNote(copy) : `${text.trimEnd()} ${copyNote(copy)}`);
