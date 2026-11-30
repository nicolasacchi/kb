// CONVPAGE — client-side find over the LOADED rows. Pure. The text searched is
// what the wire carries (server-capped prompt + answer excerpts), nothing more.
//
// "Mine only" is a prompt-only view, not an author filter: no wire field marks
// harness-injected human turns, so it hides answer excerpts and makes search
// match prompts only.

import type { ConvRow } from "../../api/generated/ConvRow";
import { filterRows, type ConvFilter } from "./conversationRows";

/** The text one row contributes to a search. */
export function searchText(row: ConvRow, mine: boolean): string {
  if (mine || row.answer === null) return row.prompt;
  return `${row.prompt}\n${row.answer}`;
}

/** Radio filter first, over the held rows; the result is what the list shows. */
export function shownRows(rows: readonly ConvRow[], filter: ConvFilter, bookmarked?: ReadonlySet<string>): ConvRow[] {
  return filterRows(rows, filter, bookmarked);
}

/** Ids of the shown rows whose text contains the query (case-insensitive, trimmed); none for an empty query. */
export function matchIds(shown: readonly ConvRow[], query: string, mine: boolean): string[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [];
  return shown.filter((r) => searchText(r, mine).toLowerCase().includes(needle)).map((r) => r.id);
}

/** Next/previous match index with wrap; -1 when there are no matches. */
export function stepMatch(count: number, current: number, dir: 1 | -1): number {
  if (count <= 0) return -1;
  if (current < 0 || current >= count) return dir === 1 ? 0 : count - 1;
  return (current + dir + count) % count;
}

/** "k of m" (1-based) or "0 matches". */
export function matchCountText(count: number, current: number): string {
  if (count === 0) return "0 matches";
  return `${Math.min(Math.max(current, 0), count - 1) + 1} of ${count}`;
}

/** Bookmarked ids that no held row carries: kept, never pruned, surfaced as "not loaded". */
export function missingBookmarks(rows: readonly ConvRow[], ids: readonly string[]): string[] {
  const held = new Set(rows.map((r) => r.id));
  return ids.filter((id) => !held.has(id));
}
