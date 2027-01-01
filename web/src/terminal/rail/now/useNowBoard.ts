// NOW2 — the project's board as the Now tab reads it: which board, whether it can be read, and the questions on it that
// wait for the operator. It reads the shared `["slate", slug]` and `["slates"]` answers, which `slate.updated`
// refreshes (#23), and starts no read of its own beside them. The project is `useTermProject`'s, so a session that is
// only presumed never names it; a session that could not be read names none, and then nothing is guessed.

import { useMemo } from "react";
import type { SlateBoardCard, SlateBoardResponse } from "../../../api/slateTypes";
import { useSlateBoard, useSlates } from "../../../hooks/useSlates";
import { isNoBoard } from "../../../lib/boardWords";
import { useTermProject } from "../../useTermProject";
import { waitingAsks } from "./boardLine";

export interface NowBoard {
  /** The project whose board this is, or null when none can be named. */
  slug: string | null;
  /** Undefined while it is read, when there is none, and for a closed one. */
  board: SlateBoardResponse | undefined;
  /** Unix seconds of the reading: the ages on the board count back from there. */
  readUnix: number;
  /** Nothing was ever posted: the first note makes the board. */
  missing: boolean;
  closed: boolean;
  /** The board, or the session that names it, could not be read, and no earlier reading is there. */
  unreadable: boolean;
  /** Nothing more is on its way. */
  settled: boolean;
  /** The questions that wait for the operator, the one asked first in front. */
  waits: SlateBoardCard[];
  retry: () => void;
}

export function useNowBoard(): NowBoard {
  const tp = useTermProject();
  const noProject = tp.failed && !tp.presumed && !tp.named;
  const slug = noProject || tp.loading ? null : tp.project;
  const read = useSlateBoard(slug ?? "");
  const { slates, loading: listLoading } = useSlates();
  // The board does not say that it is closed; the list of the boards does.
  const closed = slug !== null && slates.some((s) => s.slug === slug && s.closed);
  const board = slug === null || closed ? undefined : read.board;
  const missing = slug !== null && read.board === undefined && isNoBoard(read.error);
  const waits = useMemo(() => waitingAsks(board), [board]);
  return {
    slug,
    board,
    readUnix: Math.floor(read.updatedAt / 1000),
    missing,
    closed,
    unreadable: noProject || (slug !== null && read.board === undefined && read.error !== null && !missing),
    settled: slug !== null && !read.loading && !listLoading,
    waits,
    retry: noProject ? tp.retry : read.retry,
  };
}

/** How many questions wait on this terminal's board, for a control that stands in place of the closed panel. */
export function useQuestionCount(): number {
  return useNowBoard().waits.length;
}
