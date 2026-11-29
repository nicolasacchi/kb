// CONVPAGE — pure model of the turns the Conversation rail holds. No React, no
// fetching of its own: the chain functions take an injected `fetchPage`.
//
// Held rows are ONE contiguous, `n`-ordered list merged by turn id. The server
// pages backward only from the tail (no `conv_from`), and `n` is a sparse
// ordinal (assistant turns share the counter), so an older page is found by
// PROBING: estimate a start ordinal from the density of the rows already held,
// then follow `next_cursor` forward until the fetched rows abut the first held
// row. Only an abutting result is ever committed.

import type { ConvRow } from "../../api/generated/ConvRow";

export const PAGE = 100;
export const LOAD_ALL_CAP = 2000;
/** Above this many rows the list is windowed (virtualised). */
export const WINDOW_THRESHOLD = 150;
/** Forward chains (jump to first) read the server's largest window. */
export const FORWARD_LIMIT = 200;

/** Distinct rows merged by id, `n`-ordered; on an id clash the later argument wins. */
export function mergeById(...lists: readonly (readonly ConvRow[])[]): ConvRow[] {
  const byId = new Map<string, ConvRow>();
  for (const list of lists) for (const r of list) byId.set(r.id, r);
  return [...byId.values()].sort((a, b) => a.n - b.n);
}

/** Older rows in front of what is held (never replaces a held row). */
export function mergeOlder(held: readonly ConvRow[], older: readonly ConvRow[]): ConvRow[] {
  const have = new Set(held.map((r) => r.id));
  return mergeById(
    older.filter((r) => !have.has(r.id)),
    held,
  );
}

export interface NewestWindow {
  rows: readonly ConvRow[];
  total: number;
  gen: string;
}

export interface HeldState {
  rows: ConvRow[];
  /** `total` of the newest window: M in "N of M turns loaded". */
  total: number;
  /** `capture_gen` of the newest window the rows were validated against. */
  gen: string;
  /** True once older rows were dropped because the session changed under them. */
  reset: boolean;
}

/**
 * Does a new newest window continue the held rows? True only when the total did
 * not shrink, every shared `n` carries the same id, no held row sits inside the
 * window's `n` range without being in it, nothing is held past the window's
 * end, and the window either overlaps the held rows or abuts them (every row
 * appended since is in the window).
 */
export function windowContinues(held: HeldState, win: NewestWindow): boolean {
  if (win.rows.length === 0 || win.total < held.total) return false;
  const first = win.rows[0].n;
  const last = win.rows[win.rows.length - 1].n;
  const winByN = new Map(win.rows.map((r) => [r.n, r.id] as const));
  const heldByN = new Map(held.rows.map((r) => [r.n, r.id] as const));
  let overlap = 0;
  for (const [n, id] of winByN) {
    const h = heldByN.get(n);
    if (h === undefined) continue;
    if (h !== id) return false;
    overlap += 1;
  }
  for (const h of held.rows) {
    if (h.n > last) return false;
    if (h.n >= first && winByN.get(h.n) !== h.id) return false;
  }
  if (overlap > 0) return true;
  const heldLast = held.rows.length > 0 ? held.rows[held.rows.length - 1].n : -1;
  if (first <= heldLast) return false;
  return win.rows.length === win.total - held.total;
}

/**
 * Fold a new newest window into what is held. A continuing window is UNIONED;
 * anything else drops every older row and, if older rows existed, raises
 * `reset` (the rail captions it). Never a silent mix.
 */
export function mergeNewest(held: HeldState | null, win: NewestWindow): HeldState {
  const rows = [...win.rows];
  if (held === null || held.rows.length === 0) {
    return { rows, total: win.total, gen: win.gen, reset: held?.reset ?? false };
  }
  if (windowContinues(held, win)) {
    return { rows: mergeById(held.rows, win.rows), total: win.total, gen: win.gen, reset: held.reset };
  }
  const firstN = rows.length > 0 ? rows[0].n : Number.POSITIVE_INFINITY;
  const droppedOlder = held.rows.some((r) => r.n < firstN);
  return { rows, total: win.total, gen: win.gen, reset: held.reset || droppedOlder };
}

// --- fetching chains -------------------------------------------------------

export interface PageAnswer {
  rows: readonly ConvRow[];
  next_cursor: number | null;
  total: number;
  capture_gen: string;
}

/** One window `n >= from`; `null` when the session has no capture (404). */
export type FetchPage = (from: number, limit: number, signal?: AbortSignal) => Promise<PageAnswer | null>;

export type ChainResult =
  /** Rows strictly older than the first held row, abutting it. */
  | { kind: "ok"; rows: ConvRow[]; total: number }
  /** The probe reached ordinal 0 and found nothing older. */
  | { kind: "empty" }
  /** The capture changed (or vanished, or answered off-contract) mid-chain. */
  | { kind: "changed" };

const MAX_CHAIN_FETCHES = 60;

/** Estimated start ordinal of the page before `rows`, from the density of what is held. */
export function probeStart(rows: readonly ConvRow[], span = 1): number {
  const first = rows[0].n;
  const last = rows[rows.length - 1].n;
  const slope = rows.length > 1 ? Math.max(1, (last - first) / (rows.length - 1)) : 1;
  return Math.max(0, first - Math.ceil(PAGE * slope * span));
}

/**
 * Follow `next_cursor` forward from `from` until the fetched rows abut `stopAt`
 * (the first held ordinal). Every answer must carry `expectGen`.
 */
async function collectUntil(
  stopAt: number,
  from: number,
  limit: number,
  fetchPage: FetchPage,
  signal: AbortSignal | undefined,
  expectGen: string,
): Promise<{ kind: "ok"; rows: ConvRow[]; total: number } | { kind: "changed" }> {
  const collected: ConvRow[] = [];
  let cursor = from;
  let total = 0;
  for (let i = 0; i < MAX_CHAIN_FETCHES; i += 1) {
    const page = await fetchPage(cursor, limit, signal);
    if (page === null || page.capture_gen !== expectGen) return { kind: "changed" };
    total = page.total;
    let reached = false;
    for (const r of page.rows) {
      if (r.n < stopAt) collected.push(r);
      else reached = true;
    }
    if (reached || page.next_cursor === null || page.next_cursor === stopAt) return { kind: "ok", rows: collected, total };
    if (page.next_cursor > stopAt || page.next_cursor <= cursor) return { kind: "changed" };
    cursor = page.next_cursor;
  }
  return { kind: "changed" };
}

/** The page of rows before `held` (probe + abut). Zero new rows doubles the span. */
export async function loadOlder(
  held: readonly ConvRow[],
  fetchPage: FetchPage,
  opts: { signal?: AbortSignal; expectGen: string },
): Promise<ChainResult> {
  if (held.length === 0) return { kind: "empty" };
  const stopAt = held[0].n;
  for (let span = 1; ; span *= 2) {
    const p = probeStart(held, span);
    const res = await collectUntil(stopAt, p, PAGE, fetchPage, opts.signal, opts.expectGen);
    if (res.kind === "changed") return res;
    // A probe that overshoots a dense older region still commits one page: the
    // rows nearest the held front (the chain had to walk to them to abut).
    if (res.rows.length > 0) return { ...res, rows: res.rows.slice(-PAGE) };
    if (p === 0) return { kind: "empty" };
  }
}

/** Everything before `held`, from ordinal 0, in one chain (atomic for the caller). */
export async function loadHead(
  held: readonly ConvRow[],
  fetchPage: FetchPage,
  opts: { signal?: AbortSignal; expectGen: string },
): Promise<ChainResult> {
  if (held.length === 0) return { kind: "empty" };
  const res = await collectUntil(held[0].n, 0, FORWARD_LIMIT, fetchPage, opts.signal, opts.expectGen);
  if (res.kind === "changed") return res;
  return res.rows.length > 0 ? res : { kind: "empty" };
}

export const TOO_MANY_MESSAGE = (total: number): string =>
  `Too many turns to load (${total.toLocaleString("en-US")} above ${LOAD_ALL_CAP.toLocaleString("en-US")})`;

export const RESET_MESSAGE =
  "The session changed since these turns were loaded; earlier turns were dropped. Load earlier to reload.";
