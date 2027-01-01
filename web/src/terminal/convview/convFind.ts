// CVFIND - pure find over the turns the Conversation view holds. No React, no
// fetching. A turn is folded once for as long as its object lives (the view keeps the
// object of a turn that did not change), so a new input folds only its new turns; a
// scan walks the index per query.
//
// Keys follow the list's shipped scheme so the highlight context lines up with what
// `ConvViewList` renders: `${turn.id}:${i}` for a text run, a thinking block or a tool
// headline, `:r` for a tool result preview and `:raw` for the bounded raw result.

import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { kindOf } from "./convKinds";

export const SCAN_CAP = 200;
export const EXCERPT_CHARS = 120;

export type HitField = "text" | "headline" | "preview" | "raw" | "thinking";

/** Lower-cased, whitespace runs collapsed, trimmed (a private copy of the rail's rule). */
export function foldText(s: string): string {
  return s.trim().replace(/\s+/g, " ").toLowerCase();
}

export interface IndexEntry {
  itemIndex: number;
  field: HitField;
  /** The highlight key the list uses for this run. */
  key: string;
  /** The original text (never copied: the same string the turn holds). */
  text: string;
}

export interface TurnIndex {
  turnId: string;
  ordinal: number;
  /** One folded concatenation of every entry: a cheap per-turn reject before the entries are read. */
  folded: string;
  entries: IndexEntry[];
}

export type FindIndex = readonly TurnIndex[];

/** The searchable runs of one item, in the order the list renders them. Items the view never shows give none. */
function entriesOf(turn: Turn, item: Item, i: number, includeTools: boolean): IndexEntry[] {
  if (kindOf(turn, item) === "system") return [];
  const key = `${turn.id}:${i}`;
  const text = (t: string): IndexEntry => ({ itemIndex: i, field: "text", key, text: t });
  switch (item.item) {
    case "Prose":
      return [text(item.text)];
    case "Command":
      return [text(item.args ? `${item.name} ${item.args}` : item.name)];
    case "Decision":
      return [text([item.prompt, item.answer ?? ""].filter(Boolean).join("\n"))];
    case "PeerMessage":
      return [text(item.text)];
    default:
      break;
  }
  if (!includeTools) return [];
  switch (item.item) {
    case "ToolCall": {
      const out: IndexEntry[] = [{ itemIndex: i, field: "headline", key, text: item.headline }];
      if (item.result) {
        out.push({ itemIndex: i, field: "preview", key: `${key}:r`, text: item.result.preview });
        if (item.result.raw) out.push({ itemIndex: i, field: "raw", key: `${key}:raw`, text: item.result.raw });
      }
      return out;
    }
    case "KbCommand":
      return [text(`kb ${item.verb} ${item.args}`)];
    case "TaskEvent":
      return [text(`${item.subject} (${item.transition})`)];
    case "WorkflowCard":
      return [text([item.name, item.description].filter(Boolean).join(": "))];
    case "Thinking":
      // CVRICH1: only thinking with text is a row (an empty one was rejected as `system` above). It is
      // searched with the tool output: the server find knows prompts, answers and asks only.
      return item.text === null ? [] : [{ itemIndex: i, field: "thinking", key, text: item.text }];
    default:
      return [];
  }
}

function foldTurn(turn: Turn, includeTools: boolean): TurnIndex | null {
  const entries: IndexEntry[] = [];
  turn.items.forEach((item, i) => entries.push(...entriesOf(turn, item, i, includeTools)));
  if (entries.length === 0) return null;
  return { turnId: turn.id, ordinal: turn.ordinal, folded: entries.map((e) => foldText(e.text)).join("\n"), entries };
}

/** Turns are never changed in place, so an object's index holds for as long as the object does. */
const withTools = new WeakMap<Turn, TurnIndex | null>();
const withoutTools = new WeakMap<Turn, TurnIndex | null>();

function turnIndex(turn: Turn, includeTools: boolean): TurnIndex | null {
  const cache = includeTools ? withTools : withoutTools;
  const hit = cache.get(turn);
  if (hit !== undefined) return hit;
  const built = foldTurn(turn, includeTools);
  cache.set(turn, built);
  return built;
}

/**
 * One entry per turn that has searchable text, ordinal order. Tool output (headline,
 * result preview, raw result, kb commands, task and workflow lines) and the agent's
 * thinking are in the index only with `includeTools`. Sidechain turns are left out: the
 * view never shows them.
 */
export function buildIndex(turns: readonly Turn[], opts: { includeTools: boolean }): FindIndex {
  const out: TurnIndex[] = [];
  for (const t of [...turns].sort((a, b) => a.ordinal - b.ordinal)) {
    if (t.sidechain) continue;
    const ti = turnIndex(t, opts.includeTools);
    if (ti) out.push(ti);
  }
  return out;
}

export interface ScanHit {
  turnId: string;
  ordinal: number;
  itemIndex: number;
  field: HitField;
  key: string;
  excerpt: string;
}

export interface ScanResult {
  hits: ScanHit[];
  /** More matches exist than the cap kept. */
  capped: boolean;
}

/** About `width` chars of `flat` around the match at `at`, with an ellipsis where it was cut. */
export function excerptAround(flat: string, at: number, len: number, width = EXCERPT_CHARS): string {
  if (flat.length <= width) return flat;
  const room = Math.max(0, width - len);
  let start = Math.max(0, at - Math.floor(room / 2));
  const end = Math.min(flat.length, start + width);
  start = Math.max(0, end - width);
  return `${start > 0 ? "…" : ""}${flat.slice(start, end)}${end < flat.length ? "…" : ""}`;
}

/** The normalised needle: what the highlight and the scan both search for. */
export function needleOf(query: string): string {
  return foldText(query);
}

/** Every entry (first occurrence each) whose folded text contains the query, in turn order. */
export function scan(index: FindIndex, query: string, cap = SCAN_CAP): ScanResult {
  const needle = needleOf(query);
  const hits: ScanHit[] = [];
  if (needle === "") return { hits, capped: false };
  for (const ti of index) {
    if (!ti.folded.includes(needle)) continue;
    for (const e of ti.entries) {
      const flat = e.text.replace(/\s+/g, " ");
      const at = flat.toLowerCase().indexOf(needle);
      if (at < 0) continue;
      if (hits.length >= cap) return { hits, capped: true };
      hits.push({
        turnId: ti.turnId,
        ordinal: ti.ordinal,
        itemIndex: e.itemIndex,
        field: e.field,
        key: e.key,
        excerpt: excerptAround(flat, at, needle.length),
      });
    }
  }
  return { hits, capped: false };
}

/**
 * The highlight key of the first run of this turn that contains the query: prompt, answer
 * and ask text first, tool output only when no such run matches. Null when nothing does.
 */
export function hitKeyFor(turn: Turn, query: string): string | null {
  const needle = needleOf(query);
  if (needle === "") return null;
  for (const tools of [false, true]) {
    const ti = turnIndex(turn, tools);
    if (!ti) continue;
    for (const e of ti.entries) if (foldText(e.text).includes(needle)) return e.key;
  }
  return null;
}

/**
 * "Tool output and other text (N of M turns loaded)", or the plain form when everything is held.
 * `live` counts the turns the live tail adds beyond the capture: they are searched too, so they are
 * in both numbers, and the caption says so ("includes N live turns").
 */
export function coverageCaption(held: number, total: number, live = 0): string {
  if (live > 0) {
    const h = held + live;
    const t = Math.max(total, held) + live;
    return `Tool output and other text (${h} of ${t} turns loaded, includes ${live} live ${live === 1 ? "turn" : "turns"})`;
  }
  if (total > 0 && held < total) return `Tool output and other text (${held} of ${total} turns loaded)`;
  return `Tool output and other text (${total || held} of ${total || held} turns loaded)`;
}

/** The advance rule of the result groups: wraps; -1 when empty. */
export function step(count: number, current: number, dir: 1 | -1): number {
  if (count <= 0) return -1;
  if (current < 0 || current >= count) return dir === 1 ? 0 : count - 1;
  return (current + dir + count) % count;
}
