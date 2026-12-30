// Whether a question is still there, asked of the daemon before something acts on it.

import type { QueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import { readTermScreen } from "../api/terms";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { refreshLiveSessions } from "../lib/liveSessionsRead";
import { toast } from "../lib/toast";

/** An answer that takes longer counts as none. */
const CHECK_MS = 5_000;
/** A tap waits no longer than this before it goes where it says. */
const TAP_MS = 1_000;

export const ANSWERED_COPY = "Already answered.";

const find = (rows: LiveStatusRow[] | undefined, termId: string): LiveStatusRow | undefined => rows?.find((r) => r.term === termId);
const rowOf = (qc: QueryClient, termId: string): LiveStatusRow | undefined => find(qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY), termId);

/**
 * The agent of the terminal asks something now. A live row that says no is believed, and nothing is read. One that
 * says yes can be a moment old: the daemon looks at the screen (its read closes a question that is over), then the
 * rows are read again and their word counts. When either cannot be read the question stands.
 */
export async function agentAsks(qc: QueryClient | undefined, termId: string): Promise<boolean> {
  if (qc === undefined || rowOf(qc, termId)?.blocked !== true) return false;
  const signal = AbortSignal.timeout(CHECK_MS);
  try {
    await readTermScreen(termId, signal);
    return find(await refreshLiveSessions(qc, signal), termId)?.blocked === true;
  } catch {
    return true;
  }
}

/**
 * The same for a notice. It can be newer than the rows of a page that was asleep, so a row that says no is read again
 * before it is believed.
 */
async function noticeHolds(qc: QueryClient, termId: string): Promise<boolean> {
  if (rowOf(qc, termId)?.blocked === true) return agentAsks(qc, termId);
  try {
    return find(await refreshLiveSessions(qc, AbortSignal.timeout(CHECK_MS)), termId)?.blocked === true;
  } catch {
    return true;
  }
}

/** A tap on a notice of a question: `go` there while it is asked, else say that it is not. */
export function toQuestion(qc: QueryClient | undefined, termId: string, go: () => void): void {
  // Nobody can say it of a terminal without a live row.
  if (qc === undefined || rowOf(qc, termId) === undefined) return go();
  const late = new Promise<boolean>((done) => setTimeout(() => done(true), TAP_MS));
  void Promise.race([noticeHolds(qc, termId), late]).then((asks) => {
    if (asks) go();
    else toast.info(ANSWERED_COPY);
  });
}
