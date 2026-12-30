// CONVPAGE — client-side find over the LOADED rows. Pure. The text searched is
// what the wire carries (server-capped prompt + answer excerpts), nothing more.
//
// "Mine only" is a prompt-only view, not an author filter: no wire field marks
// harness-injected human turns, so it hides answer excerpts and makes search
// match prompts only. CONV3: a browser-local turn note is always searchable (it
// is the operator's own text and always shown), Mine only or not.

import type { ConvRow } from "../../api/generated/ConvRow";
import { filterRows, type ConvFilter } from "./conversationRows";

/** The text one row contributes to a search: prompt, answer excerpt (not under Mine only), the turn's note. */
export function searchText(row: ConvRow, mine: boolean, note?: string): string {
  const base = mine || row.answer === null ? row.prompt : `${row.prompt}\n${row.answer}`;
  return note ? `${base}\n${note}` : base;
}

const NO_NOTES: Readonly<Record<string, string>> = Object.freeze({});

/** Radio filter first, over the held rows; the result is what the list shows. */
export function shownRows(rows: readonly ConvRow[], filter: ConvFilter, bookmarked?: ReadonlySet<string>): ConvRow[] {
  return filterRows(rows, filter, bookmarked);
}

/** Ids of the shown rows whose text contains the query (case-insensitive, trimmed); none for an empty query. */
export function matchIds(
  shown: readonly ConvRow[],
  query: string,
  mine: boolean,
  notes: Readonly<Record<string, string>> = NO_NOTES,
): string[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [];
  return shown.filter((r) => searchText(r, mine, notes[r.id]).toLowerCase().includes(needle)).map((r) => r.id);
}

/** Ids whose NOTE contains the query, held or not (notes are local, so an unloaded turn still matches). */
export function noteMatchIds(notes: Readonly<Record<string, string>>, query: string): string[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return [];
  return Object.keys(notes).filter((id) => notes[id].toLowerCase().includes(needle));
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

/** Bookmarked (or noted) ids that no held row carries: kept, never pruned, surfaced as "not loaded". */
export function missingBookmarks(rows: readonly ConvRow[], ids: readonly string[]): string[] {
  const held = new Set(rows.map((r) => r.id));
  return ids.filter((id) => !held.has(id));
}

/** One entry of the server lane's hit list: a server match or a (local) note match. */
export interface FindHit {
  id: string;
  /** The turn's ordinal; null for a noted turn that is not loaded (notes carry ids only). */
  n: number | null;
  field: "prompt" | "answer" | "ask" | "note";
  excerpt: string;
  /** The conversation went back from this turn. A turn found by a note alone does not say. */
  leftBehind?: boolean;
}

const NOTE_HIT_CHARS = 160;

/**
 * The server lane's hits: the server's matches (already ordered by `n`) plus the turns whose NOTE
 * matches and that the server did not list, oldest first; a noted turn that is not loaded has no
 * ordinal and lists last. Notes never leave the browser, so they are matched here, never sent.
 */
export function mergeFindHits(
  server: readonly { n: number; id: string; field: string; excerpt: string; left_behind?: boolean }[],
  notes: Readonly<Record<string, string>>,
  query: string,
  held: readonly ConvRow[],
): FindHit[] {
  const out: FindHit[] = server.map((m) => ({
    id: m.id,
    n: m.n,
    field: m.field === "answer" || m.field === "ask" ? m.field : "prompt",
    excerpt: m.excerpt,
    ...(m.left_behind ? { leftBehind: true } : {}),
  }));
  const seen = new Set(out.map((h) => h.id));
  const ordinals = new Map(held.map((r) => [r.id, r.n] as const));
  const extra: FindHit[] = [];
  for (const id of noteMatchIds(notes, query)) {
    if (seen.has(id)) continue;
    const text = notes[id].replace(/\s+/g, " ").trim();
    extra.push({ id, n: ordinals.get(id) ?? null, field: "note", excerpt: text.length > NOTE_HIT_CHARS ? `${text.slice(0, NOTE_HIT_CHARS - 1)}…` : text });
  }
  const all = [...out, ...extra];
  return all.sort((a, b) => (a.n ?? Number.MAX_SAFE_INTEGER) - (b.n ?? Number.MAX_SAFE_INTEGER));
}
