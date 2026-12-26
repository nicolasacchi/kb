// Where a comment stands in a diff, and where it stands after the file changed. Pure.
//
// A comment keeps the lines it was written on. When the file is read again they are looked for: the same lines at
// another number are still the ones that were meant, and the comment goes with them. Lines that are not there any
// more are not guessed at: the comment stays, with its own copy of them.

import type { NumberedRow } from "../rail/changes/diffModel";

/** `new`: lines of the file as it is now. `old`: removed lines. `both`: a range over both. */
export type Side = "new" | "old" | "both";

export interface Anchor {
  side: Side;
  /** Line numbers, of the old text for `old`, else of the new one. */
  from: number;
  to: number;
  /** The lines as the diff has them, sign and all; the first KEEP of them. */
  quote: string[];
}

/** More lines of a range are not kept: these find it again. */
export const KEEP = 20;
/** Of a line this much is kept and compared. */
const LINE_CHARS = 400;
/** A lone line shorter than this ("}", "") is everywhere: it is found only at its own number. */
const TELLING_CHARS = 4;

const cut = (text: string): string => text.slice(0, LINE_CHARS);
const numbered = (r: NumberedRow): boolean => r.oldNo !== null || r.newNo !== null;
const numberOf = (side: Side, r: NumberedRow): number | null => (side === "old" ? r.oldNo : r.newNo);

function belongs(side: Side, r: NumberedRow): boolean {
  if (side === "new") return r.newNo !== null;
  if (side === "old") return r.kind === "del";
  return numbered(r);
}

/** The number a line is shown and named by. */
export function shownNumber(r: NumberedRow): number | null {
  return r.newNo ?? r.oldNo;
}

/** The lines between the places `a` and `b` of `rows`, or null when none of them has a number. */
export function anchorOf(rows: readonly NumberedRow[], a: number, b: number): Anchor | null {
  const picked = rows.slice(Math.min(a, b), Math.max(a, b) + 1).filter(numbered);
  if (picked.length === 0) return null;
  const removed = picked.filter((r) => r.kind === "del").length;
  const side: Side = removed === 0 ? "new" : removed === picked.length ? "old" : "both";
  const numbers = picked.map((r) => numberOf(side, r)).filter((n) => n !== null);
  return {
    side,
    from: Math.min(...numbers),
    to: Math.max(...numbers),
    quote: picked.slice(0, KEEP).map((r) => cut(r.text)),
  };
}

export interface Place {
  /** The last of its lines in `rows`: the comment stands under it. */
  last: number;
  from: number;
  to: number;
}

/** Where the lines of `anchor` are in `rows` now; the nearest when they are there more than once. Null: not any more. */
export function locate(rows: readonly NumberedRow[], anchor: Anchor): Place | null {
  const { side, quote } = anchor;
  if (quote.length === 0) return null;
  // A line that is committed by now has another sign and is the same line.
  const bare = side !== "both";
  const wanted = bare ? quote.map((q) => q.slice(1)) : quote;
  const textOf = (r: NumberedRow): string => (bare ? cut(r.text).slice(1) : cut(r.text));
  const pool = rows.flatMap((row, i) => (belongs(side, row) ? [{ row, i }] : []));
  const telling = quote.length > 1 || (quote[0]?.slice(1).trim().length ?? 0) >= TELLING_CHARS;

  let best: { start: number; from: number } | null = null;
  for (let start = 0; start + wanted.length <= pool.length; start++) {
    if (!wanted.every((w, k) => textOf(pool[start + k]!.row) === w)) continue;
    const from = pool.slice(start, start + wanted.length).map((p) => numberOf(side, p.row)).find((n) => n !== null) ?? anchor.from;
    if (!telling && from !== anchor.from) continue;
    if (best === null || Math.abs(from - anchor.from) < Math.abs(best.from - anchor.from)) best = { start, from };
  }
  if (best === null) return null;
  const to = best.from + (anchor.to - anchor.from);
  // A range longer than what was kept of it ends where its last number is.
  const end = pool[best.start + wanted.length - 1]!.i;
  const far = quote.length < KEEP ? undefined : pool.find((p) => p.i > end && numberOf(side, p.row) === to)?.i;
  return { last: far ?? end, from: best.from, to };
}

/** "Line 12", "Lines 12 to 14", "Removed line 12". */
export function placeWords(at: Pick<Anchor, "side" | "from" | "to"> | null): string {
  if (at === null) return "The whole file";
  const one = at.from === at.to;
  const which = one ? `line ${at.from}` : `lines ${at.from} to ${at.to}`;
  if (at.side === "old") return `Removed ${which}`;
  return which.charAt(0).toUpperCase() + which.slice(1);
}
