// TERMUI — which terminal's peek card is showing. A module-level in-memory
// store (browser-local, never persisted): triggers write it, PeekHost reads it
// through usePeekTarget(). It holds ONE target at most, so there is never more
// than one card, and every timing rule of the card lives here:
//
//   * a card appears after the pointer has rested PEEK_DWELL_MS on a trigger;
//   * while a card shows, or within PEEK_WARM_MS of one hiding, the next
//     trigger shows at once (moving along a list does not wait again);
//   * a card hides PEEK_HIDE_MS after its trigger is left, so crossing the gap
//     between two rows does not flicker;
//   * a dismissed card (Escape) stays away until its trigger is left.

import { useSyncExternalStore } from "react";

export type PeekSide = "right" | "left" | "below";

/** The trigger's box in viewport coordinates (`getBoundingClientRect()`), captured at request time. */
export interface PeekRect {
  top: number;
  left: number;
  right: number;
  bottom: number;
}

export interface PeekTarget {
  termId: string;
  rect: PeekRect;
  side: PeekSide;
}

export const PEEK_DWELL_MS = 300;
export const PEEK_WARM_MS = 250;
export const PEEK_HIDE_MS = 120;

type Timer = ReturnType<typeof setTimeout>;

let target: PeekTarget | null = null;
/** The request waiting out its dwell. */
let pending: PeekTarget | null = null;
let showTimer: Timer | undefined;
let hideTimer: Timer | undefined;
/** Epoch ms the last card hid by itself; null after a dismissal (which is never warm). */
let hiddenAt: number | null = null;
/** The dismissed terminal: its trigger must be left before it can show again. */
let suppressed: string | null = null;
const listeners = new Set<() => void>();

function setTarget(next: PeekTarget | null): void {
  if (target === next) return;
  target = next;
  for (const l of listeners) l();
}

function clearShow(): void {
  clearTimeout(showTimer);
  showTimer = undefined;
  pending = null;
}

function clearHide(): void {
  clearTimeout(hideTimer);
  hideTimer = undefined;
}

function sameTarget(a: PeekTarget, b: PeekTarget): boolean {
  return (
    a.termId === b.termId &&
    a.side === b.side &&
    a.rect.top === b.rect.top &&
    a.rect.left === b.rect.left &&
    a.rect.right === b.rect.right &&
    a.rect.bottom === b.rect.bottom
  );
}

/** Ask for the card of `termId`, anchored to `rect`. A new request replaces any other. */
export function requestPeek(termId: string, rect: PeekRect, side: PeekSide = "right"): void {
  if (suppressed === termId) return;
  suppressed = null;
  clearHide();
  const next: PeekTarget = {
    termId,
    rect: { top: rect.top, left: rect.left, right: rect.right, bottom: rect.bottom },
    side,
  };
  const warm = hiddenAt !== null && Date.now() - hiddenAt < PEEK_WARM_MS;
  if (target !== null || warm) {
    clearShow();
    // A repeated request for what already shows keeps the snapshot reference.
    if (target === null || !sameTarget(target, next)) setTarget(next);
    return;
  }
  if (pending !== null && pending.termId === termId) {
    // Pointer and focus on the same trigger: one dwell, not two.
    pending = next;
    return;
  }
  clearShow();
  pending = next;
  showTimer = setTimeout(() => {
    const due = pending;
    clearShow();
    setTarget(due);
  }, PEEK_DWELL_MS);
}

/**
 * The trigger was left. With a `termId`, only that terminal's request or card
 * is cancelled, so a late leave from an old trigger never hides a newer card.
 */
export function cancelPeek(termId?: string): void {
  if (termId === undefined || suppressed === termId) suppressed = null;
  if (pending !== null && (termId === undefined || pending.termId === termId)) clearShow();
  if (target === null || hideTimer !== undefined) return;
  if (termId !== undefined && target.termId !== termId) return;
  hideTimer = setTimeout(() => {
    hideTimer = undefined;
    hiddenAt = Date.now();
    setTarget(null);
  }, PEEK_HIDE_MS);
}

/** Hide at once (Escape, a press) and keep that terminal's card away until its trigger is left. */
export function dismissPeek(): void {
  const id = target?.termId ?? pending?.termId ?? null;
  clearShow();
  clearHide();
  if (id === null) return;
  suppressed = id;
  hiddenAt = null;
  setTarget(null);
}

export function peekTarget(): PeekTarget | null {
  return target;
}

export function __resetPeekControl(): void {
  clearShow();
  clearHide();
  hiddenAt = null;
  suppressed = null;
  setTarget(null);
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

/** The terminal whose card shows now, with its anchor; null when no card shows. */
export function usePeekTarget(): PeekTarget | null {
  return useSyncExternalStore(subscribe, peekTarget, peekTarget);
}
