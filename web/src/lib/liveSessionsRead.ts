// The one read of the live session rows, for the hook that polls them (`hooks/useLiveSessions.ts`) and for code
// that needs their newest word before it acts. Every reader of the cache sees the same rows: a question that was
// answered on this page is taken off here (`answeredHere.ts`).

import { replaceEqualDeep, type QueryClient } from "@tanstack/react-query";
import { fetchLiveStatus, type LiveStatusRow } from "../api/sessions";
import { withoutAnswered } from "./answeredHere";
import { LIVE_SESSIONS_KEY } from "./liveSessionsKey";

/** A read that hangs (the machine slept, the network changed) is a failed one by then. */
const READ_MS = 10_000;

/** Counts the reads: the one with this number is the newest that began. */
let newest = 0;

export async function readLiveSessions(signal?: AbortSignal): Promise<LiveStatusRow[]> {
  newest += 1;
  const started = Date.now();
  const late = AbortSignal.timeout(READ_MS);
  return withoutAnswered(await fetchLiveStatus(signal ? AbortSignal.any([signal, late]) : late), started);
}

/**
 * Read the rows now, put them into the cache and return them. Throws when they cannot be read; the cache then stays.
 * When another read began meanwhile (an event told of a new question), the cache is left to that one: it knows more.
 */
export async function refreshLiveSessions(qc: QueryClient, signal?: AbortSignal): Promise<LiveStatusRow[]> {
  const reading = readLiveSessions(signal);
  const mine = newest;
  const rows = await reading;
  if (newest !== mine) return rows;
  // One that began earlier must not land on top of this one.
  await qc.cancelQueries({ queryKey: LIVE_SESSIONS_KEY, exact: true });
  if (newest === mine) qc.setQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY, (was) => shareLiveRows(was, rows));
  return rows;
}

/** `b` is `a` passed through `replaceEqualDeep`, so equal values are identical: true when only `since_secs` differs. */
function onlyElapsedMoved(a: LiveStatusRow, b: LiveStatusRow): boolean {
  const ra: Record<string, unknown> = a;
  const rb: Record<string, unknown> = b;
  for (const k in rb) if (k !== "since_secs" && rb[k] !== ra[k]) return false;
  for (const k in ra) if (k !== "since_secs" && !(k in rb)) return false;
  return true;
}

/**
 * The query's structural sharing. A row (matched by `session_id`) whose every
 * field but `since_secs` is deep-equal to the previous answer's is the previous
 * OBJECT; when every row is reused in the same order the result is the previous
 * ARRAY, so an unchanged poll re-renders no subscriber. A changed row still
 * shares its unchanged nested values.
 */
export function shareLiveRows(prev: LiveStatusRow[] | undefined, next: LiveStatusRow[]): LiveStatusRow[] {
  if (prev === undefined) return next;
  let bySid: Map<string, LiveStatusRow> | null = null;
  let same = prev.length === next.length;
  const out = next.map((row, i) => {
    let was: LiveStatusRow | undefined = prev[i];
    if (was?.session_id !== row.session_id) {
      // Out of place: find it by id (built once, only for an answer that moved).
      bySid ??= new Map(prev.map((r): [string, LiveStatusRow] => [r.session_id, r]));
      was = bySid.get(row.session_id);
    }
    let keep = row;
    if (was !== undefined) {
      const merged = replaceEqualDeep(was, row);
      keep = merged === was || onlyElapsedMoved(was, merged) ? was : merged;
    }
    if (keep !== prev[i]) same = false;
    return keep;
  });
  return same ? prev : out;
}
