// CONVPAGE test kit: a synthetic session and a stub that mirrors the server's
// windowing (crates/kb-core view.rs `conversation()`): tail window without
// `conv_from` (next_cursor = start of the previous page), forward window with
// it (next_cursor = first row after the window). Synthetic content only.

import type { ConvRow } from "../../api/generated/ConvRow";
import type { FetchPage, PageAnswer } from "./convPages";

export function mkRow(i: number, n: number, over: Partial<ConvRow> = {}): ConvRow {
  return {
    n,
    id: `t-${i.toString(16).padStart(12, "0")}`,
    ts: null,
    prompt: `synthetic prompt ${i}`,
    answer: `synthetic answer ${i}`,
    asks: [],
    commits: [],
    files_touched: 0,
    errors: 0,
    subagents: { n: 0, errors: 0 },
    ...over,
  };
}

/** `count` rows, 1-based index i, ordinals `step * i` (sparse when step > 1). */
export function mkRows(count: number, step = 3): ConvRow[] {
  return Array.from({ length: count }, (_, k) => mkRow(k + 1, step * (k + 1)));
}

export interface ServerWindow {
  total: number;
  from: number | null;
  next_cursor: number | null;
  capture_gen: string;
  rows: ConvRow[];
}

export function serverWindow(all: readonly ConvRow[], gen: string, opts: { from?: number; limit?: number }): ServerWindow {
  const limit = Math.min(200, Math.max(1, opts.limit ?? 100));
  let start: number;
  let end: number;
  if (opts.from !== undefined) {
    const f = opts.from;
    start = all.findIndex((r) => r.n >= f);
    if (start < 0) start = all.length;
    end = Math.min(start + limit, all.length);
  } else {
    start = Math.max(0, all.length - limit);
    end = all.length;
  }
  let next: number | null;
  if (opts.from !== undefined) next = all[end]?.n ?? null;
  else next = start > 0 ? (all[Math.max(0, start - limit)]?.n ?? null) : null;
  const rows = all.slice(start, end);
  return { total: all.length, from: rows[0]?.n ?? null, next_cursor: next, capture_gen: gen, rows };
}

/** A FetchPage over a fixed session; every call is recorded as `[from, limit]`. */
export function stubFetchPage(all: readonly ConvRow[], gen: string, calls: [number, number][] = []): FetchPage {
  return async (from, limit) => {
    calls.push([from, limit]);
    const w = serverWindow(all, gen, { from, limit });
    const a: PageAnswer = { rows: w.rows, next_cursor: w.next_cursor, total: w.total, capture_gen: w.capture_gen };
    return a;
  };
}
