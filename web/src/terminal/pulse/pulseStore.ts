// TERMUI — the pulse of each live session: a short in-memory history (run
// state spans, context and cost points, a tool trail) accumulated from the
// live-status rows the SPA already polls, because the daemon reports current
// values only. Pure module state: no React, no fetch, no timer, no storage
// (a reload starts empty). Run state comes from the daemon's rows through
// `runOfLive`, never from screen text. Bounded per session and across
// sessions; a snapshot is immutable and keeps its identity until that
// session's data changes.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { runOfLive } from "../hub/runState";

export interface PulseSpan {
  run: "needs" | "working" | "stalled" | "idle";
  /** Unix seconds; spans of one session are contiguous and ordered. */
  from: number;
  to: number;
}

export interface PulsePoint {
  /** Unix seconds the value was observed. */
  t: number;
  v: number;
}

export interface PulseTool {
  name: string;
  /** Unix seconds the harness started the tool. */
  at: number;
}

export interface PulseSeries {
  /** The first held span's `from`. */
  since: number;
  spans: readonly PulseSpan[];
  /** Context use, 0..100. */
  ctx: readonly PulsePoint[];
  cost: readonly PulsePoint[];
  tools: readonly PulseTool[];
}

const MAX_SPANS = 120;
const MAX_POINTS = 240;
const MAX_TOOLS = 32;
const MAX_SESSIONS = 64;
/** How far back a session's first span may reach (seconds). */
const FIRST_SPAN_REACH = 3600;
/** An unchanged value is repeated once this old, so a flat stretch still has points (seconds). */
const HEARTBEAT = 60;
/** A session no row has named for this long is dropped (seconds). */
const IDLE_DROP = 7200;

// Which lists changed since the last snapshot was cut (`Entry.stale` bits).
const SPANS = 1;
const CTX = 2;
const COST = 4;
const TOOLS = 8;
/** Nothing but the open span's end moved: the state it draws is the same, a little longer. */
const GREW = 16;

interface Entry {
  // Append-only lists. An element is never mutated once stored (the open
  // span is REPLACED when it grows), so a snapshot's shallow copy stays true.
  spans: PulseSpan[];
  ctx: PulsePoint[];
  cost: PulsePoint[];
  tools: PulseTool[];
  /** `nowUnix` of the last call whose rows named this session. */
  touched: number;
  stale: number;
  snap: PulseSeries | null;
}

const sessions = new Map<string, Entry>();
const listeners = new Set<() => void>();

function append<T>(list: T[], item: T, cap: number): void {
  list.push(item);
  if (list.length > cap) list.shift();
}

/** The `Entry.stale` bit of what this answer changed in the spans, or 0. */
function recordSpan(e: Entry, row: LiveStatusRow, now: number): number {
  const run = runOfLive(row);
  // When this run began by the daemon's clock: the block for a needs row, else the state.
  const began = run === "needs" ? (row.blocked_since_unix ?? row.since_unix) : row.since_unix;
  const known = Number.isFinite(began) && began <= now;
  const at = e.spans.length - 1;
  const last = e.spans[at];
  if (last === undefined) {
    e.spans.push({ run, from: known ? Math.max(began, now - FIRST_SPAN_REACH) : now, to: now });
    return SPANS;
  }
  if (last.run === run) {
    if (now <= last.to) return 0;
    e.spans[at] = { run, from: last.from, to: now };
    return GREW;
  }
  // A clock that stepped back never yields a span that ends before it starts.
  const end = Math.max(now, last.to);
  // The previous span closes exactly where the new one begins: at the
  // daemon's start time when that falls after the last sighting, else now.
  const from = known && began > last.to ? began : end;
  if (from !== last.to) e.spans[at] = { run: last.run, from: last.from, to: from };
  append(e.spans, { run, from, to: end }, MAX_SPANS);
  return SPANS;
}

function recordPoint(list: PulsePoint[], v: number | undefined, now: number): boolean {
  if (typeof v !== "number" || !Number.isFinite(v)) return false;
  const last = list[list.length - 1];
  if (last !== undefined && last.v === v && now - last.t < HEARTBEAT) return false;
  append(list, { t: now, v }, MAX_POINTS);
  return true;
}

function recordTool(list: PulseTool[], row: LiveStatusRow): boolean {
  const name = row.last_tool;
  const at = row.last_tool_at;
  if (!name || typeof at !== "number" || !Number.isFinite(at)) return false;
  if (list[list.length - 1]?.at === at) return false;
  append(list, { name, at }, MAX_TOOLS);
  return true;
}

/** Drops sessions gone quiet for `IDLE_DROP`, then the least recently touched beyond `MAX_SESSIONS`. */
function evict(now: number): boolean {
  let dropped = false;
  for (const [sid, e] of sessions) {
    if (now - e.touched >= IDLE_DROP) {
      sessions.delete(sid);
      dropped = true;
    }
  }
  const over = sessions.size - MAX_SESSIONS;
  if (over <= 0) return dropped;
  // Among equally recent sessions the newest entry goes first, so a live list
  // longer than the cap keeps the same sessions' history instead of rotating it away.
  const oldestFirst = [...sessions].reverse().sort((a, b) => a[1].touched - b[1].touched);
  for (const [sid] of oldestFirst.slice(0, over)) sessions.delete(sid);
  return true;
}

function notify(): void {
  for (const l of listeners) l();
}

/**
 * Fold one live-status answer into the history. `nowUnix` is the caller's
 * clock in Unix seconds. Sessions absent from `rows` keep their history (an
 * ended session stays viewable) until eviction. Listeners hear at most one
 * notification per call, and none when nothing changed.
 */
export function recordLive(rows: readonly LiveStatusRow[], nowUnix: number): void {
  let changed = false;
  for (const row of rows) {
    let e = sessions.get(row.session_id);
    if (e === undefined) {
      e = { spans: [], ctx: [], cost: [], tools: [], touched: nowUnix, stale: 0, snap: null };
      sessions.set(row.session_id, e);
    }
    e.touched = nowUnix;
    const stale =
      recordSpan(e, row, nowUnix) |
      (recordPoint(e.ctx, row.status?.context_pct, nowUnix) ? CTX : 0) |
      (recordPoint(e.cost, row.status?.cost_usd, nowUnix) ? COST : 0) |
      (recordTool(e.tools, row) ? TOOLS : 0);
    if (stale !== 0) {
      e.stale |= stale;
      changed = true;
    }
  }
  if (evict(nowUnix)) changed = true;
  if (changed) notify();
}

/**
 * The session's history, or null when none is held. Same object until that session's data changes.
 * `drawnTo` (Unix seconds) is the end of the window the caller draws: a snapshot whose open span
 * already reaches it stands while that span only grows, since the growth is outside the picture.
 * The snapshot catches up with the next change, or when the window's end moves past it.
 */
export function getPulse(sid: string, drawnTo = Infinity): PulseSeries | null {
  const e = sessions.get(sid);
  if (e === undefined) return null;
  const prev = e.snap;
  if (prev !== null && (e.stale === 0 || (e.stale === GREW && (prev.spans[prev.spans.length - 1]?.to ?? 0) >= drawnTo))) return prev;
  // A list that did not change keeps the previous snapshot's array, so a chart keyed on it does not redraw.
  const spans = prev !== null && (e.stale & (SPANS | GREW)) === 0 ? prev.spans : e.spans.slice();
  const next: PulseSeries = {
    since: spans[0]?.from ?? e.touched,
    spans,
    ctx: prev !== null && (e.stale & CTX) === 0 ? prev.ctx : e.ctx.slice(),
    cost: prev !== null && (e.stale & COST) === 0 ? prev.cost : e.cost.slice(),
    tools: prev !== null && (e.stale & TOOLS) === 0 ? prev.tools : e.tools.slice(),
  };
  e.snap = next;
  e.stale = 0;
  return next;
}

export function subscribePulse(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

export function __resetPulse(): void {
  if (sessions.size === 0) return;
  sessions.clear();
  notify();
}
