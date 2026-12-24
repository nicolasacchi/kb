import { useCallback, useEffect, useRef } from "react";
import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  fetchReading,
  putReadMark,
  type ReadMark,
  type ReadingSummary,
} from "../api/reading";
import type { ReadState } from "../api/generated/ReadState";
import { isEditableTarget } from "../lib/keymap";
import { toast } from "../lib/toast";
import type { Progress } from "./useReadingProgress";

/// Does this corpus record reading (`reading_progress`)? Not a request of its
/// own: every visit's open response says so, and `useArtifactVisit` puts the
/// answer here.
export const recordsReadingKey = (kb: string) => ["recordsReading", kb] as const;

/// The read state of the open document and the one action on it. `null` when
/// the daemon did not answer, or while the corpus is not known to record
/// reading (it refuses a mark then): nothing to show, and `x` is inert.
export type ReadMarkControl = {
  state: ReadState;
  /// Set by hand; null when the state comes from the reading itself.
  mark: ReadMark | null;
  toggle: () => void;
};

/// What the reader sees: a mark by hand decides, else the server's state, which
/// this session's own scrolling may already have passed.
export function shownReadState(
  s: Pick<ReadingSummary, "state" | "mark">,
  live: Progress | null | undefined,
): ReadState {
  if (s.mark || s.state === "read") return s.state;
  if (live?.isDone) return "read";
  return live && live.pct > 0 ? "in_progress" : s.state;
}

// Reading beacons raise no event, so a mark they clear is noticed by asking
// again shortly after the reading moved.
const RECHECK_MS = 2000;

export function useReadMark(
  kb: string,
  id: string | null,
  live: Progress | null | undefined,
): ReadMarkControl | null {
  const queryClient = useQueryClient();
  // Under the ["readingProgress", kb] prefix: whatever moves the percentages
  // in the lists moves this state too (the SSE bridge owns that).
  const q = useQuery({
    queryKey: ["readingProgress", kb, "doc", id] as const,
    enabled: !!kb && !!id,
    queryFn: ({ signal }) =>
      fetchReading(kb, id as string, { lite: true, signal }),
  });
  const records = useQuery<boolean>({
    queryKey: recordsReadingKey(kb),
    queryFn: skipToken,
  });
  const summary = records.data ? (q.data ?? null) : null;

  const put = useCallback(
    async (mark: ReadMark | null): Promise<boolean> => {
      if (!id) return false;
      try {
        const place = await putReadMark(kb, id, mark);
        queryClient.setQueryData<ReadingSummary | null>(
          ["readingProgress", kb, "doc", id],
          (old) =>
            old && {
              ...old,
              state: place.state,
              mark: place.mark,
              completion_pct: place.max_pct,
            },
        );
      } catch (e) {
        toast.err(`could not change the mark: ${String(e)}`);
        return false;
      }
      // The lists follow the daemon's `history.recorded`, here and in every
      // other tab. Only the desk is on no event.
      void queryClient.invalidateQueries({ queryKey: ["desk"] });
      return true;
    },
    [kb, id, queryClient],
  );

  const state = summary && shownReadState(summary, live);
  const mark = summary?.mark ?? null;
  const toggle = useCallback(() => {
    if (!state) return;
    const next = state === "read" ? "unread" : "read";
    void put(next).then((ok) => {
      if (ok) {
        toast.ok(`Marked as ${next}`, {
          label: "Undo",
          onClick: () => void put(mark),
        });
      }
    });
  }, [state, mark, put]);

  // `x`, from the page or forwarded by the document's frame. Marks and
  // registers take the next letter as their slot in a sibling listener, so
  // wait until every listener has run: a key someone used is not ours.
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "x" || e.repeat) return;
      if (e.metaKey || e.ctrlKey || e.altKey || isEditableTarget(e.target)) return;
      setTimeout(() => {
        if (!e.defaultPrevented) toggleRef.current();
      }, 0);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const livePct = live?.pct ?? 0;
  useEffect(() => {
    if (mark !== "unread" || livePct === 0) return;
    const t = setTimeout(() => {
      void queryClient.invalidateQueries({ queryKey: ["readingProgress", kb] });
    }, RECHECK_MS);
    return () => clearTimeout(t);
  }, [mark, livePct, kb, queryClient]);

  return state ? { state, mark, toggle } : null;
}
