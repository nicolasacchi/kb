// CONVCOPY — "Copy answer" of the Conversation rail: pure helpers plus the one
// on-demand fetch. The rail row carries a capped preview of the final answer;
// this reads the FULL text of the same item through the existing `/view` turn
// window. Nothing here runs on render or hover: only a click calls it.

import type { QueryClient } from "@tanstack/react-query";
import type { ConvRow } from "../../api/generated/ConvRow";
import type { Turn } from "../../api/generated/Turn";
import { fetchConvRowEnd, fetchTurnSpan } from "../../api/sessions";

export type CopyAnswerResult = { kind: "ok"; text: string } | { kind: "none" };
export type CopyAnswer = (row: ConvRow) => Promise<CopyAnswerResult>;

/** Texts above this many characters are reported with their size in the success toast. */
export const LARGE_ANSWER_CHARS = 200_000;

export interface Span {
  from: number;
  /** null = open-ended (the last row). */
  to: number | null;
}

/** The ordinal span of a row: its anchor up to the turn before the next anchor. */
export function spanOf(n: number, nextN: number | null): Span {
  return { from: n, to: nextN === null ? null : nextN - 1 };
}

/**
 * The last prose of the span's non-sidechain assistant turns, untruncated: the
 * same item the server's capped `answer` preview is cut from. null when the
 * span has none.
 */
export function fullAnswerOf(turns: readonly Turn[], from: number, to: number | null): string | null {
  let answer: string | null = null;
  for (const t of turns) {
    if (t.sidechain || t.role !== "assistant") continue;
    if (t.ordinal < from || (to !== null && t.ordinal > to)) continue;
    for (const item of t.items) {
      if (item.item === "Prose") answer = item.text;
    }
  }
  return answer;
}

/**
 * The server degrades a malformed or out-of-range window to the 50-turn tail,
 * so a span is trusted only when it starts at the anchor turn the row names.
 */
export function coversRange(turns: readonly Turn[], rowId: string, from: number): boolean {
  const first = turns[0];
  return first !== undefined && first.ordinal === from && first.id === rowId;
}

export const answerKey = (sid: string, rowId: string) => ["sessions", "conversation", sid, "answer", rowId] as const;

/**
 * A one-shot read (never a subscription: nothing observes this key). Two
 * requests: the row's end, then its turn span. `none` = the answer is not
 * captured (404, a changed session, no prose); a network/HTTP error rejects.
 */
export function makeCopyAnswer(qc: QueryClient, sid: string): CopyAnswer {
  return (row) =>
    qc.fetchQuery<CopyAnswerResult>({
      queryKey: answerKey(sid, row.id),
      staleTime: 0,
      gcTime: 5_000,
      retry: false,
      queryFn: async ({ signal }) => {
        const end = await fetchConvRowEnd(sid, row.n, signal);
        if (end.kind === "none" || end.firstId !== row.id) return { kind: "none" };
        const span = spanOf(row.n, end.nextN);
        const got = await fetchTurnSpan(sid, { from: span.from, to: span.to, signal });
        if (got.kind === "none" || !coversRange(got.turns, row.id, span.from)) return { kind: "none" };
        const text = fullAnswerOf(got.turns, span.from, span.to);
        return text === null || text === "" ? { kind: "none" } : { kind: "ok", text };
      },
    });
}
