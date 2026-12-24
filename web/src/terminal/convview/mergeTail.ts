// TAILSPA - pure merge of the live tail onto the captured turns the Conversation view holds. No React,
// no fetch. The rules:
//
//   * A capture always wins by turn id: a tail turn whose id is held is dropped, and when a capture
//     lands the tail is dropped up to the capture's newest turn.
//   * The one exception is the turn still being written (`provisional`) whose id the capture already
//     holds as an earlier part of it (the route re-sends it for that reason): the tail's version is
//     fresher, so it REPLACES the captured one in the same slot.
//   * Tail turns append after the newest captured turn, in tail order. Their ordinals are the view's
//     own (after the newest held ordinal) and are never a key: rows key on the turn id.
//   * An unstable id (minted from an ordinal that restarts at each window) is never matched by id; it
//     is dropped as soon as the newest captured turn's `ts` reaches its own.
//   * `gap:true` (the capture's newest turn is outside what the daemon could read) shows NO tail turn:
//     the turns between the capture and the first returned one are missing, and a guess is never drawn.
//   * An answer for another session, or one that predates the held capture and does not contain the
//     capture's newest turn, is discarded.

import type { Turn } from "../../api/generated/Turn";
import type { TailResult } from "../../api/convTail";
import { sameTurn } from "./mergeTurns";

/** A tail turn as the view renders it: a plain `Turn` plus whether it is still being written. */
export type TailTurnView = Turn & { provisional: boolean };

export interface MergedTail {
  /** Tail turns to append after the captured ones, in order. */
  turns: TailTurnView[];
  /** Captured turn id -> the fresher provisional version that replaces it in place. */
  replacements: ReadonlyMap<string, TailTurnView>;
  /** True when the tail could not be joined to the capture (see above). */
  gap: boolean;
  /** The id of the turn still being written, when there is one (always the last turn shown). */
  provisionalId?: string;
  /** Turns the tail returned that are not shown because of a gap (a lower bound, not the true count). */
  hidden: number;
}

const NONE: ReadonlyMap<string, TailTurnView> = new Map();

export const EMPTY_MERGE: MergedTail = { turns: [], replacements: NONE, gap: false, hidden: 0 };

/** The newest non-sidechain turn id of the held captured turns (highest ordinal); null when none. */
export function newestHeldId(held: readonly Turn[]): string | null {
  let best: Turn | null = null;
  for (const t of held) {
    if (t.sidechain) continue;
    if (best === null || t.ordinal > best.ordinal) best = t;
  }
  return best ? best.id : null;
}

function tsMs(ts: string | null): number | null {
  if (ts === null) return null;
  const n = Date.parse(ts);
  return Number.isNaN(n) ? null : n;
}

export function mergeTail(held: readonly Turn[], tail: TailResult | undefined, ctx: { sid?: string } = {}): MergedTail {
  if (!tail || !tail.available) return EMPTY_MERGE;
  if (ctx.sid !== undefined && tail.sessionId !== null && tail.sessionId !== ctx.sid) return EMPTY_MERGE;

  const heldNewest = newestHeldId(held);
  const heldIds = new Set<string>();
  let maxOrdinal = -1;
  let newestTs: number | null = null;
  for (const t of held) {
    heldIds.add(t.id);
    if (t.ordinal > maxOrdinal) maxOrdinal = t.ordinal;
    if (t.id === heldNewest) newestTs = tsMs(t.ts);
  }

  let incoming = tail.turns;
  const current = tail.requestedAfter === heldNewest;
  if (!current) {
    // The held capture moved since the request: keep only what follows the capture's newest turn, and
    // only when the answer provably contains it.
    const at = heldNewest === null ? -1 : incoming.findIndex((t) => t.id === heldNewest);
    if (at < 0) return EMPTY_MERGE;
    incoming = incoming.slice(at + 1);
  }

  if (tail.gap) {
    return { ...EMPTY_MERGE, gap: true, hidden: incoming.filter((t) => !heldIds.has(t.id)).length };
  }

  const out: TailTurnView[] = [];
  const replacements = new Map<string, TailTurnView>();
  const lastIdx = incoming.length - 1;
  incoming.forEach((t, i) => {
    const { provisional: wireProv, stable, ...turn } = t;
    // Only the final turn of the answer can be the one being written.
    const provisional = wireProv && i === lastIdx;
    if (stable && heldIds.has(t.id)) {
      if (provisional && current) {
        const slot = held.find((h) => h.id === t.id);
        if (slot) replacements.set(t.id, { ...turn, ordinal: slot.ordinal, provisional: true });
      }
      return;
    }
    if (!stable) {
      // Never matched by id: dropped once a capture's newest turn is at least as new.
      const mine = tsMs(t.ts);
      if (newestTs !== null && mine !== null && newestTs >= mine) return;
    }
    out.push({ ...turn, ordinal: maxOrdinal + 1 + out.length, provisional });
  });

  const last = out[out.length - 1];
  const provisionalId = last?.provisional ? last.id : replacements.size > 0 ? [...replacements.keys()][0] : undefined;
  return { turns: out, replacements, gap: false, hidden: 0, ...(provisionalId !== undefined ? { provisionalId } : {}) };
}

/**
 * Keep the previous object for every tail turn that says exactly what it said before, so a poll that
 * only grew the newest turn re-renders that one row (rows are memoised on turn identity). When nothing
 * at all changed the previous merge itself comes back, so whatever is derived from it is not built again.
 */
export function reuseTail(prev: MergedTail | undefined, next: MergedTail): MergedTail {
  if (!prev) return next;
  const byId = new Map<string, TailTurnView>();
  for (const t of prev.turns) byId.set(t.id, t);
  for (const t of prev.replacements.values()) byId.set(t.id, t);
  const same = (n: TailTurnView): TailTurnView => {
    const p = byId.get(n.id);
    return p && p.provisional === n.provisional && sameTurn(p, n) ? p : n;
  };
  const turns = next.turns.map(same);
  const replacements = new Map<string, TailTurnView>();
  for (const [k, v] of next.replacements) replacements.set(k, same(v));
  const unchanged =
    prev.gap === next.gap &&
    prev.hidden === next.hidden &&
    prev.provisionalId === next.provisionalId &&
    prev.turns.length === turns.length &&
    prev.turns.every((t, i) => t === turns[i]) &&
    prev.replacements.size === replacements.size &&
    [...replacements].every(([k, v]) => prev.replacements.get(k) === v);
  return unchanged ? prev : { ...next, turns, replacements };
}
