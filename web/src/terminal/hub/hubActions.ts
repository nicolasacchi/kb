// HUBACT — the pure rules behind a hub row's actions. No React, no network.
//
// A row is "ended" when its pane died (tier `ended`) or its holder is gone
// (`stale`): the two leftovers `kill` clears. A live row can be ended and
// duplicated; an ended row can be restarted (resumed in its cwd), duplicated
// or removed. Restart needs a resume token the runner will accept, a tool and a
// folder; when the row lacks one it is never guessed: Restart says so and leads
// to the launcher, which asks.

import { isLaunchHarness, validateCwd } from "../../lib/termLaunch";
import { openTermParam } from "../../lib/termId";
import { resumeRefusal } from "./launchResume";
import { buildHubUrl, type HubRow } from "./termHub";

/** The problem type HUBGUARD answers a launch over `[terminal] max_terms` with. */
export const TERMINAL_CAP_TYPE = "urn:kb:errors:terminal-cap";

/** `door`: the launcher, when it can still go on from there. */
export type RestartPlan = { ok: true; sid: string } | { ok: false; why: string; door: string | null };

export interface RowActions {
  restart: RestartPlan;
  duplicate: boolean;
  /** Its folder is known and a holder is there to read it, so what changed in it can be reviewed. */
  review: boolean;
  /** The row's action is called End: the terminal is live. */
  end: boolean;
  /** The row's action is called Remove: its pane died or its holder is gone (stale, reap-only). */
  remove: boolean;
  /**
   * The row is only not answering. Restart asks first and says that it may still be running.
   */
  unanswering: boolean;
  /**
   * Exactly the host-local command the Copy action writes to the clipboard, or
   * null when the id is not a plain token (it is interpolated into a shell
   * command, so anything outside the `openTermParam` grammar is refused).
   */
  attachText: string | null;
}

/** Ended = the pane died or the holder is gone; `kill` is what clears it. */
export function isEndedRow(row: HubRow): boolean {
  return row.tier === "ended" || row.term.pane_dead || row.term.stale || row.term.ended !== undefined;
}

export interface ClearCompletedPlan {
  /**
   * What one "Clear completed" removes, in row order; empty means there is nothing to offer. A stale
   * target is removed reap-only (BPH-A4): a holder that answers after all is left running.
   */
  targets: { id: string; stale: boolean }[];
  /** The confirm's title and body. */
  title: string;
  body: string;
}

/**
 * What a BULK removal ("Clear completed") acts on: every ended row, a dead pane or a stale holder.
 * A stale row only means one missed probe, so it is removed reap-only (the runner refuses when a
 * holder answers) and the page names any row that turned out to be alive. A live row is never a target.
 */
export function clearCompletedPlan(rows: readonly HubRow[]): ClearCompletedPlan {
  const targets = rows
    .filter(isEndedRow)
    .map((r) => ({ id: r.term.id, stale: r.term.stale === true && !r.term.pane_dead }));
  const n = targets.length;
  return {
    targets,
    title: `Remove ${n} ended terminal${n === 1 ? "" : "s"}`,
    body: "This clears the ended entries and their exit statuses from the list. Running terminals are not touched.",
  };
}

/** The session id a restart resumes: the verified binding, else the launch-time one. */
export function resumeToken(row: HubRow): string | null {
  const sid = row.term.session_id ?? row.term.resume_sid;
  return typeof sid === "string" && sid !== "" ? sid : null;
}

function restartPlan(row: HubRow): RestartPlan {
  if (!isEndedRow(row)) return { ok: false, why: "this terminal is still running", door: null };
  const { harness, cwd } = row.term;
  const sid = resumeToken(row);
  if (sid === null) {
    // A shell has no session to choose. A row without a tool is one kb lost the facts of.
    const door = !harness || isLaunchHarness(harness) ? buildHubUrl({ launch: true, past: true }) : null;
    return { ok: false, why: "kb does not know which session ran in it", door };
  }
  const refusal = resumeRefusal({ session_id: sid });
  if (refusal !== null) return { ok: false, why: refusal, door: null };
  // A second program on one session is not started from here: the daemon refuses it. Who wants one asks for it on the
  // session's page.
  if (row.outside === true || row.term.ended?.resume.unavailable === "already_open") {
    const why = row.outside === true ? "its session runs outside kb now" : "its session runs somewhere else already";
    return { ok: false, why, door: null };
  }
  if (isLaunchHarness(harness) && cwd !== null && validateCwd(cwd) === null) return { ok: true, sid };
  return { ok: false, why: "choose where its session goes on", door: buildHubUrl({ launch: true, resume: sid }) };
}

export function rowActions(row: HubRow): RowActions {
  // "Remove" is for a row that is over: a dead pane, or a stale holder (removed reap-only, so one
  // that answers after all is left alone, BPH-A4). A live row only ever offers End.
  const over = isEndedRow(row);
  return {
    restart: restartPlan(row),
    duplicate: isLaunchHarness(row.term.harness) && row.term.cwd !== null && validateCwd(row.term.cwd) === null,
    review: openTermParam(row.term.id) !== null && !!row.term.cwd && row.term.ended === undefined,
    end: !over,
    remove: over,
    unanswering: row.term.stale && !row.term.pane_dead,
    attachText: openTermParam(row.term.id) === null ? null : `kb-term attach ${row.term.id}`,
  };
}

/** The server's own words from a `TermsApiError` message ("<title>: <detail>"). */
export function problemDetail(message: string): string {
  const i = message.indexOf(": ");
  const d = i >= 0 ? message.slice(i + 2).trim() : message.trim();
  return d === "" ? message : d;
}
