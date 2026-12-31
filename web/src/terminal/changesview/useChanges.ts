// The list Review changes shows, and whether the folder has moved on since. Key ["term","changes",termId,base],
// with the id of the copy when it is another one than the terminal's own folder.
//
// The list on screen changes only when the reader asks for it: a file that jumps while he reads or writes is worse
// than an old one that says so. No event says that a file was written, so the list is asked for again behind the
// one on screen and only compared: when the live status of the agent moved (that read exists already, with its own
// event), and while the agent works at most every CHECK_MS. No stream and no interval of its own (#23, #24), and
// nothing while the page is hidden.

import { useCallback, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient, type UseQueryOptions, type UseQueryResult } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import { useNowTick } from "../../hooks/useNowTick";
import type { ChangesBase } from "../rail/changes/diffApi";
import { fetchChanges, sameChanges } from "./changesApi";

/** While the agent works the folder is compared at most this often. */
export const CHECK_MS = 30_000;

type Moves = Pick<LiveStatusRow, "state" | "since_unix" | "last_tool_at">;

/** Another value when the agent began, ended or did something that the live status tells. */
export function moveOf(live: Moves | null | undefined): string {
  return live ? `${live.state} ${live.since_unix} ${live.last_tool_at ?? ""}` : "";
}

/** Whether the folder is worth another look now. */
export function checkDue(i: { working: boolean; moved: boolean; checkedAt: number; now: number }): boolean {
  return i.moved || (i.working && i.now - i.checkedAt >= CHECK_MS);
}

export interface Changes {
  query: UseQueryResult<TermChangesAnswer>;
  /** The folder is not as the list on screen says. */
  newer: boolean;
  refresh: () => void;
}

export const changesKey = (termId: string, base: ChangesBase, copy: string | null): readonly string[] => ["term", "changes", termId, base, ...(copy === null ? [] : [copy])];

export function changesOptions(termId: string, base: ChangesBase, copy: string | null): UseQueryOptions<TermChangesAnswer> {
  return {
    queryKey: changesKey(termId, base, copy),
    queryFn: ({ signal }) => fetchChanges(termId, base, copy, signal),
    staleTime: 0,
    gcTime: CHECK_MS,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  };
}

export function useChanges(termId: string, base: ChangesBase, live: Moves | null | undefined, copy: string | null = null): Changes {
  const qc = useQueryClient();
  const query = useQuery<TermChangesAnswer>(changesOptions(termId, base, copy));
  const { data, dataUpdatedAt, isFetching, refetch } = query;

  // The answer that is newer than the one on screen says so only for that one.
  const [newerThan, setNewerThan] = useState<TermChangesAnswer | null>(null);
  const move = moveOf(live);
  const working = live?.state === "working" || live?.state === "stalled";
  const now = useNowTick(CHECK_MS / 3);
  const looked = useRef({ at: 0, move });
  useEffect(() => {
    looked.current = { at: dataUpdatedAt, move: looked.current.move };
  }, [dataUpdatedAt]);
  const newer = data !== undefined && newerThan === data;

  const busy = useRef<AbortController | null>(null);
  useEffect(() => () => busy.current?.abort(), [termId, base, copy]);
  useEffect(() => {
    if (data === undefined || isFetching || newer || busy.current !== null || document.visibilityState === "hidden") return;
    const { at, move: before } = looked.current;
    if (!checkDue({ working, moved: move !== before, checkedAt: at, now: Date.now() })) return;
    looked.current = { at: Date.now(), move };
    const mine = new AbortController();
    busy.current = mine;
    fetchChanges(termId, base, copy, mine.signal)
      .then(
        (next) => {
          if (!mine.signal.aborted && !sameChanges(data, next)) setNewerThan(data);
        },
        // The list on screen stays as good as it was; the next look may succeed.
        () => undefined,
      )
      .finally(() => {
        if (busy.current === mine) busy.current = null;
      });
  }, [termId, base, copy, data, isFetching, newer, working, move, now]);

  const refresh = useCallback((): void => {
    setNewerThan(null);
    void refetch();
    // A file that was written again has another key and is read by itself. One that failed is asked for again.
    void qc.invalidateQueries({ queryKey: ["term", "diff", termId], predicate: (q) => q.state.status === "error" });
  }, [refetch, qc, termId]);

  return { query, newer, refresh };
}
