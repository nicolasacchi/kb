// ASKBAR - whether the agent of a terminal asks now, for whoever is about to write to it: a message, a file, a Stop.
// The live row can be old where the agent does not report the answer; a check (`agentAsks`) that finds the question
// gone is remembered for that one question and for a short while, so what is asked without waiting (a file that is
// written, the Stop button) knows it too. Kept in memory only.

import type { QueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/sessions";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { agentAsks } from "../attach/attach";
import { rowAsks } from "./askFacts";

/** A check is trusted for this long: a new question may come up in the same second as the last one. */
export const CHECKED_MS = 10_000;

const answered = new Map<string, { since: number | undefined; at: number }>();

export function liveRowOf(qc: QueryClient | undefined, termId: string): LiveStatusRow | undefined {
  return qc?.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.term === termId);
}

/** The question of `row` was found answered a moment ago. */
export function foundAnswered(row: LiveStatusRow, termId: string, now: number = Date.now()): boolean {
  const was = answered.get(termId);
  return was !== undefined && was.since === row.blocked_since_unix && now - was.at <= CHECKED_MS;
}

/**
 * Whether the agent asks now. A plain boolean when that is known at once; a promise while the screen is read.
 * `told` is what the caller was told, for a terminal of which the page has no row.
 */
export function asksNow(qc: QueryClient | undefined, termId: string, told: boolean): boolean | Promise<boolean> {
  const row = liveRowOf(qc, termId);
  if (qc === undefined || row === undefined) return told;
  if (!rowAsks(row)) return false;
  return agentAsks(qc, termId).then((asks) => {
    if (asks) answered.delete(termId);
    else {
      answered.set(termId, { since: row.blocked_since_unix, at: Date.now() });
      void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
    }
    return asks;
  });
}

/** Test-only reset. */
export function resetStillAskingForTests(): void {
  answered.clear();
}
