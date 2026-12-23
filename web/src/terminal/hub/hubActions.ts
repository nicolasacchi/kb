// HUBACT — the pure rules behind a hub row's actions. No React, no network.
//
// A row is "ended" when its pane died (tier `ended`) or its holder is gone
// (`stale`): the two leftovers `kill` clears. A live row can be ended and
// duplicated; an ended row can be restarted (resumed in its cwd), duplicated
// or removed. Restart needs a resume token the runner will accept; when the
// row has none the action is disabled with the reason, never guessed.

import { isLaunchHarness, validateCwd } from "../../lib/termLaunch";
import { openTermParam } from "../../lib/termId";
import { resumeRefusal } from "./launchResume";
import type { HubRow } from "./termHub";

/** The problem type HUBGUARD answers a launch over `[terminal] max_terms` with. */
export const TERMINAL_CAP_TYPE = "urn:kb:errors:terminal-cap";

export type RestartPlan = { ok: true; sid: string } | { ok: false; why: string };

export interface RowActions {
  restart: RestartPlan;
  duplicate: boolean;
  /** The row's kill is called End: it runs, or it is not answering and may run. */
  end: boolean;
  /** The row's kill is called Remove: the runner reported its pane dead. */
  remove: boolean;
  /**
   * The row is only not answering. Every action that kills it (End, Restart)
   * asks first and says that it may still be running.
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
  return row.tier === "ended" || row.term.pane_dead || row.term.stale;
}

export interface ClearCompletedPlan {
  /** The ids one "Clear completed" removes, in row order; empty means there is nothing to offer. */
  targets: string[];
  /** The confirm's title and body: what goes, and what stays although it is filed under Completed. */
  title: string;
  body: string;
}

/**
 * What a BULK removal ("Clear completed") acts on: the rows the runner itself
 * reported as ended (a dead pane). Never a row that is only stale. "Not
 * answering" is one missed probe as far as this browser knows: the holder may
 * be alive, and the kill that clears an entry would end it. Such a row is
 * ended one at a time, by its own End, or not at all, and the confirm
 * says that it stays.
 */
export function clearCompletedPlan(rows: readonly HubRow[]): ClearCompletedPlan {
  const targets = rows.filter((r) => r.term.pane_dead).map((r) => r.term.id);
  const left = rows.filter((r) => r.term.stale && !r.term.pane_dead).length;
  const n = targets.length;
  const stays =
    left === 0
      ? ""
      : left === 1
        ? " 1 terminal that is not answering stays: end it with its own End."
        : ` ${left} terminals that are not answering stay: end each with its own End.`;
  return {
    targets,
    title: `Remove ${n} ended terminal${n === 1 ? "" : "s"}`,
    body: `This clears the ended entries and their exit statuses from the list. Running terminals are not touched.${stays}`,
  };
}

/** The session id a restart resumes: the verified binding, else the launch-time one. */
export function resumeToken(row: HubRow): string | null {
  const sid = row.term.session_id ?? row.term.resume_sid;
  return typeof sid === "string" && sid !== "" ? sid : null;
}

function restartPlan(row: HubRow): RestartPlan {
  if (!isEndedRow(row)) return { ok: false, why: "this terminal is still running" };
  const sid = resumeToken(row);
  if (sid === null) return { ok: false, why: "this terminal never bound a session to resume" };
  const refusal = resumeRefusal({
    session_id: sid,
    harness: row.term.harness ?? "",
    cwd: row.term.cwd ?? undefined,
  });
  return refusal === null ? { ok: true, sid } : { ok: false, why: refusal };
}

export function rowActions(row: HubRow): RowActions {
  // "Remove" is for a pane the runner reported dead. A row that is only not answering is filed
  // under Completed, but nobody knows it stopped: its action is End, and its confirm says why.
  const dead = row.term.pane_dead;
  return {
    restart: restartPlan(row),
    duplicate: isLaunchHarness(row.term.harness) && row.term.cwd !== null && validateCwd(row.term.cwd) === null,
    end: !dead,
    remove: dead,
    unanswering: row.term.stale && !dead,
    attachText: openTermParam(row.term.id) === null ? null : `kb-term attach ${row.term.id}`,
  };
}

/** The server's own words from a `TermsApiError` message ("<title>: <detail>"). */
export function problemDetail(message: string): string {
  const i = message.indexOf(": ");
  const d = i >= 0 ? message.slice(i + 2).trim() : message.trim();
  return d === "" ? message : d;
}
