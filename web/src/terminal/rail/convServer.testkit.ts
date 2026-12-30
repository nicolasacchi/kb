// CONVPAGE test kit: a synthetic session and a stub that mirrors the server's
// windowing (crates/kb-core view.rs `conversation()`): tail window without
// `conv_from` (next_cursor = start of the previous page), forward window with
// it (next_cursor = first row after the window). Synthetic content only.

import type { ConvFind } from "../../api/generated/ConvFind";
import type { ConvMatch } from "../../api/generated/ConvMatch";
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

/** Full-text overrides per turn id: text the wire previews would have cut (the stub searches these). */
export type FullText = Readonly<Record<string, { prompt?: string; answer?: string }>>;

/**
 * The server's `conv_q` answer (crates/kb-core view.rs `conv_find`) over synthetic rows: a
 * case-insensitive substring over the full prompt then answer (`inScope` "prompt" = prompt only),
 * whitespace collapsed, a query under 2 chars = no block, at most 100 listed matches with
 * `total_matches` counting all.
 */
export function mirrorFind(all: readonly ConvRow[], rawQ: string | null, inScope: string | null, full: FullText = {}, end: string | null = null): ConvFind | undefined {
  const q = (rawQ ?? "").split(/\s+/).filter(Boolean).join(" ").slice(0, 100);
  if (q.length < 2) return undefined;
  const needle = q.toLowerCase();
  const promptOnly = inScope === "prompt";
  // The server centres its excerpt on the hit; a prefix would drop a word past the first 160 chars.
  const around = (t: string, n: string): string => {
    const at = Math.max(0, t.toLowerCase().indexOf(n));
    return t.slice(Math.max(0, at - 60), Math.max(0, at - 60) + 160);
  };
  const matches: ConvMatch[] = [];
  let total = 0;
  for (const r of all) {
    const p = (full[r.id]?.prompt ?? r.prompt).split(/\s+/).filter(Boolean).join(" ");
    const a = (full[r.id]?.answer ?? r.answer ?? "").split(/\s+/).filter(Boolean).join(" ");
    const inPrompt = p.toLowerCase().includes(needle);
    const inAnswer = !promptOnly && a.toLowerCase().includes(needle);
    if (!inPrompt && !inAnswer) continue;
    total += 1;
    if (end === "newest" && matches.length === 100) matches.shift();
    if (matches.length < 100) matches.push({ n: r.n, id: r.id, field: inPrompt ? "prompt" : "answer", excerpt: around(inPrompt ? p : a, needle), left_behind: false });
  }
  return { q, scope: promptOnly ? "prompt" : "all", total_matches: total, truncated: total > matches.length, matches };
}
