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
  end: boolean;
  remove: boolean;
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
  const ended = isEndedRow(row);
  return {
    restart: restartPlan(row),
    duplicate: isLaunchHarness(row.term.harness) && row.term.cwd !== null && validateCwd(row.term.cwd) === null,
    end: !ended,
    remove: ended,
    attachText: openTermParam(row.term.id) === null ? null : `kb-term attach ${row.term.id}`,
  };
}

/** The server's own words from a `TermsApiError` message ("<title>: <detail>"). */
export function problemDetail(message: string): string {
  const i = message.indexOf(": ");
  const d = i >= 0 ? message.slice(i + 2).trim() : message.trim();
  return d === "" ? message : d;
}
