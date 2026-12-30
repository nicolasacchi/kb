// A question that was answered on this page goes from every list, bar and counter at once.
//
// The daemon hears of the answer a moment later, and a read of the live rows that was already on its way still has
// the question. So the answer is remembered: the cached rows lose the question now, and `withoutAnswered` takes it
// off every read that began too early to know. The first read that began late enough is the truth, and brings the
// question back when it is still asked. It is asked for here. When no read comes through, the question is back
// after `HOLD_MS`: then nobody knows, and the daemon's last word stands. Another question is never hidden.
//
// In memory only, and only the live rows: no other cache, no storage, nothing goes to the daemon.

import type { QueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import { requestKey } from "../terminal/phone/choiceKeys";
import { LIVE_SESSIONS_KEY } from "./liveSessionsKey";
import { patchQuery } from "./patchQuery";

/** A read that begins this long after the answer knows of it. */
export const TRUTH_AFTER_MS = 2_500;
/** Without such a read the question is hidden no longer than this. */
export const HOLD_MS = 8_000;

interface Mark {
  at: number;
  /** A read that began after the answer said that nothing is asked: the question is not given back. */
  over: boolean;
  timers: Array<ReturnType<typeof setTimeout>>;
}

/** By session and question. */
const marks = new Map<string, Mark>();

const idOf = (row: LiveStatusRow): string => `${row.session_id}|${requestKey(row)}`;

function drop(id: string): void {
  for (const t of marks.get(id)?.timers ?? []) clearTimeout(t);
  marks.delete(id);
}

/** What a row says of its question. */
const ASKED = ["request", "blocked_tool", "detail_reason", "blocked_since_unix", "asks_unsure", "asks_more"] as const;

function quiet(row: LiveStatusRow): LiveStatusRow {
  const out: Record<string, unknown> = { ...row, blocked: false };
  for (const k of ASKED) delete out[k];
  return out as LiveStatusRow;
}

function asking(row: LiveStatusRow, was: LiveStatusRow): LiveStatusRow {
  const from: Record<string, unknown> = was;
  const out: Record<string, unknown> = { ...row, blocked: true };
  for (const k of ASKED) if (from[k] !== undefined) out[k] = from[k];
  return out as LiveStatusRow;
}

/** `rows` with each row that `pick` takes changed; the same array when it takes none. */
function change(rows: LiveStatusRow[], pick: (r: LiveStatusRow) => boolean, to: (r: LiveStatusRow) => LiveStatusRow): LiveStatusRow[] {
  return rows.some(pick) ? rows.map((r) => (pick(r) ? to(r) : r)) : rows;
}

const hidden = (r: LiveStatusRow): boolean => r.blocked === true && marks.has(idOf(r));

/** Other questions of the session are open beside the one that the row shows. */
const asksMore = (row: LiveStatusRow): boolean => {
  const { asks_more: n } = row as { asks_more?: unknown };
  return typeof n === "number" && n > 0;
};

/**
 * The question that `row` asks was answered here. With more of them open the page cannot tell which one the answer
 * was for, and the session waits in any case: then the row stays until the daemon says it.
 */
export function markAnswered(qc: QueryClient | undefined, row: LiveStatusRow): void {
  if (qc === undefined || row.blocked !== true || asksMore(row)) return;
  const id = idOf(row);
  if (marks.has(id)) return;
  const back = (): void => {
    const over = marks.get(id)?.over === true;
    drop(id);
    if (over) return;
    patchQuery<LiveStatusRow[]>(qc, LIVE_SESSIONS_KEY, (rows) =>
      change(
        rows,
        (r) => r.session_id === row.session_id && r.blocked !== true,
        (r) => asking(r, row),
      ),
    );
  };
  marks.set(id, {
    at: Date.now(),
    over: false,
    timers: [setTimeout(() => void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY }), TRUTH_AFTER_MS + 50), setTimeout(back, HOLD_MS)],
  });
  patchQuery<LiveStatusRow[]>(qc, LIVE_SESSIONS_KEY, (rows) => change(rows, hidden, quiet));
}

/** The answer of a read that began at `startedMs`, without the questions it could not know were answered. */
export function withoutAnswered(rows: LiveStatusRow[], startedMs: number): LiveStatusRow[] {
  for (const [id, m] of [...marks]) {
    if (startedMs >= m.at + TRUTH_AFTER_MS) drop(id);
    else if (startedMs >= m.at && rows.some((r) => r.blocked !== true && id.startsWith(`${r.session_id}|`))) m.over = true;
  }
  return marks.size === 0 ? rows : change(rows, hidden, quiet);
}

export function __resetAnswered(): void {
  for (const id of [...marks.keys()]) drop(id);
}
