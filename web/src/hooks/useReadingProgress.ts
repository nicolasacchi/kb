import { useQuery } from "@tanstack/react-query";
import { fetchHistory, type HistoryEntry } from "../api/history";

export type Progress = { pct: number; isDone: boolean };

const FETCH_LIMIT = 200;
const EMPTY_MAP = new Map<string, Progress>();

// Reading progress per artifact (G5): how far the person has got, whatever
// the last visit was and on whichever device. The daemon decides both numbers
// (`read_pct`, `read_state` on the person's own open rows; one rule for the
// website and the reader surface), so opening a document again never puts it
// back to 0%. The SSE bridge invalidates ["readingProgress", kb] on
// `history.recorded` (and gap resync).
//
// Returns an empty Map until the first fetch resolves, so callers treat
// `progress.get(id) === undefined` identically to "no progress
// recorded" — the chip doesn't render either way. No "0%" noise.
//
// Per H6: the website's scroll and dwell beacons do NOT emit
// `history.recorded` (a visit, a page turn on the reader surface and a mark
// do), so within a session the chip lags behind active scroll until the next
// such event. Glanceable signal, not a live readout.
//
// K12 (re-render stability, formerly a hand-rolled store): the gallery
// + detail mounts share ONE cache entry; the queryFn returns the raw
// entry rows so react-query's structural sharing keeps the data
// reference stable when a refetch returns identical content, and the
// module-level `select` is memoized on that reference — so the Map
// identity only changes when the progress actually changed, and Cards
// don't re-render on no-op refetches.

export function progressOf(entries: HistoryEntry[]): Map<string, Progress> {
  const next = new Map<string, Progress>();
  for (const e of entries) {
    if (!e.artifact_id || !e.read_state || e.read_state === "unread") continue;
    const isDone = e.read_state === "read";
    const pct = e.read_pct ?? 0;
    if (isDone || pct > 0) next.set(e.artifact_id, { pct, isDone });
  }
  return next;
}

export function useReadingProgress(
  kb: string | undefined,
): Map<string, Progress> {
  const q = useQuery({
    queryKey: ["readingProgress", kb] as const,
    enabled: !!kb,
    queryFn: ({ signal }) =>
      fetchHistory(kb as string, { kind: "open", limit: FETCH_LIMIT, signal }),
    select: progressOf,
  });
  return q.data ?? EMPTY_MAP;
}
