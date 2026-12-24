// TURNSLIM: the optional markers the lean `/view` shape adds to a tool result, and the
// comparison that lets a lean turn and a full turn of the same capture count as one. No React.
//
// The generated bindings describe the FULL shape (`raw_lines`, `input_view`, a whole `raw`).
// A lean read (`?fields=...,lean`) leaves `raw_lines` and `input_view` off. A windowed one may
// also replace a result body over the server's cap with `raw: ""` plus these marks; `turns=all`
// keeps every body whole.
// A daemon that predates the token answers the full shape; every reader here copes with both.

import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";

type ToolItem = Extract<Item, { item: "ToolCall" }>;

export interface LeanMarks {
  /** The body was left off the lean read; fetch the full turn to see it. */
  raw_truncated?: boolean;
  /** The body's real size in bytes (only with `raw_truncated`). */
  raw_bytes?: number;
}

/** The lean marks on a tool result (both absent on a full-shape result). */
export function leanMarks(result: NonNullable<ToolItem["result"]>): LeanMarks {
  return result as unknown as LeanMarks;
}

/** True when the held result carries only a stub of its body. */
export function isTruncatedResult(item: ToolItem): boolean {
  return !!item.result && leanMarks(item.result).raw_truncated === true;
}

/** Ordinals of the turns that still hold at least one stubbed (truncated) tool result. */
export function stubbedOrdinals(turns: readonly Turn[]): number[] {
  const out: number[] = [];
  for (const t of turns) {
    if (t.items.some((it) => it.item === "ToolCall" && isTruncatedResult(it))) out.push(t.ordinal);
  }
  return out;
}

/**
 * The Find coverage arithmetic over the captured turns held and the live tail. A captured turn that a
 * live turn replaces (same `id`) is searched through the live copy, so a stub there is neither
 * subtracted from `searchable` nor read whole (`stubs` lists only the ordinals still to be filled).
 * `liveExtra` counts live turns beyond the capture (a replaced captured turn is already in `held`).
 */
export function liveCoverage(
  heldList: readonly Turn[],
  liveTurns: readonly Turn[],
  held: number,
): { stubs: number[]; searchable: number; liveExtra: number } {
  const liveIds = new Set(liveTurns.map((t) => t.id));
  const heldIds = new Set(heldList.map((t) => t.id));
  const stubs = stubbedOrdinals(heldList.filter((t) => !liveIds.has(t.id)));
  return { stubs, searchable: held - stubs.length, liveExtra: liveTurns.filter((t) => !heldIds.has(t.id)).length };
}

/**
 * Size to show for a result's body, in BYTES: the real byte count when the body was left off
 * (`raw_bytes`), else the held body's UTF-16 length (equal to bytes for ASCII; used only as a
 * display and fold-sizing hint, never as a limit).
 */
export function resultSize(result: NonNullable<ToolItem["result"]>): number {
  const m = leanMarks(result);
  return m.raw_truncated === true && typeof m.raw_bytes === "number" ? m.raw_bytes : result.raw.length;
}

/** Structural equality of plain JSON values (no allocation; stops at the first difference). */
export function jsonEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!jsonEqual(a[i], b[i])) return false;
    return true;
  }
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  for (const k of ka) {
    if (!Object.prototype.hasOwnProperty.call(b, k)) return false;
    if (!jsonEqual((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k])) return false;
  }
  return true;
}

/**
 * `held` (possibly the full shape) and `fetched` (possibly lean) say the same thing about
 * one item. A lean tool call is the same as a held full one when everything it carries
 * matches and its truncated body is a stub of the held body; a held stub is NEVER the same
 * as a fetched full body (the full one must replace it). TOOLVIEW: the typed `view` is compared
 * whole (it is small and bounded), so a refetch that gains or upgrades one replaces the held item.
 */
export function sameItem(held: Item, fetched: Item): boolean {
  if (held.item !== "ToolCall" || fetched.item !== "ToolCall") return jsonEqual(held, fetched);
  if (
    held.name !== fetched.name ||
    held.kind !== fetched.kind ||
    held.headline !== fetched.headline ||
    held.unpaired !== fetched.unpaired ||
    held.path_for_link !== fetched.path_for_link ||
    !jsonEqual(held.view, fetched.view)
  ) {
    return false;
  }
  const h = held.result;
  const f = fetched.result;
  if (!h || !f) return !h && !f;
  if (h.preview !== f.preview || h.is_error !== f.is_error) return false;
  const hm = leanMarks(h);
  const fm = leanMarks(f);
  if (fm.raw_truncated === true) {
    // A stub stands for a body of `raw_bytes`: same as the held body only when held is whole
    // and that long, or held is the very same stub.
    if (hm.raw_truncated === true) return hm.raw_bytes === fm.raw_bytes;
    return typeof fm.raw_bytes === "number" && new TextEncoder().encode(h.raw).length === fm.raw_bytes;
  }
  return hm.raw_truncated !== true && h.raw === f.raw;
}
