// TERMUI — which terminal's peek card is showing. A module-level in-memory
// store (browser-local, never persisted): triggers and the card write it,
// PeekHost reads it through usePeekTarget(). It holds ONE target at most, so
// there is never more than one card, and every timing rule of the card lives
// here:
//
//   * a card appears after the pointer has rested PEEK_DWELL_MS on a trigger;
//     within PEEK_WARM_MS of one hiding, the next shows at once;
//   * a card is HELD by its trigger (pointer or keyboard focus on it) and by
//     the card itself (pointer on it). It hides PEEK_HIDE_MS after the last of
//     the two let go, so the pointer can cross the gap from the trigger onto
//     the card and back (the card is hoverable);
//   * while a card shows, another trigger takes over after PEEK_SWAP_MS, not at
//     once: the way to the card may cross a sliver of the next row, and that
//     must not take the card away. Reaching the card drops the takeover;
//   * a dismissed card (Escape, a press elsewhere) stays away until its
//     trigger is left;
//   * the anchor box is the trigger's box at the moment the card appears (not
//     when the pointer arrived). When the trigger then moves (a scroll), the
//     card follows it (movePeek) or goes (hidePeek): a card is never left
//     where its trigger used to be.

import { useSyncExternalStore } from "react";

export type PeekSide = "right" | "left" | "below";

/** The trigger's box in viewport coordinates (`getBoundingClientRect()`), as a plain snapshot. */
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
  /** The trigger element, when the request named it: what a scroll must contain to move the trigger. */
  anchor?: Element;
}

export const PEEK_DWELL_MS = 300;
export const PEEK_WARM_MS = 250;
/** The grace after trigger and card are both left: long enough to cross the gap between them. */
export const PEEK_HIDE_MS = 200;
/** How long another trigger must be rested on before it takes a showing card over. */
export const PEEK_SWAP_MS = 120;

type Timer = ReturnType<typeof setTimeout>;

let target: PeekTarget | null = null;
/** The request waiting out its dwell, or its turn to take the showing card over. */
let pending: PeekTarget | null = null;
let showTimer: Timer | undefined;
let hideTimer: Timer | undefined;
/** The showing card's trigger is hovered or focused. */
let onTrigger = false;
/** The pointer is on the showing card. */
let onCard = false;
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

/** A new card (or none): held by its trigger, which just asked for it; nobody is on the card yet. */
function put(next: PeekTarget | null): void {
  clearShow();
  clearHide();
  onTrigger = next !== null;
  onCard = false;
  setTarget(next);
}

/** Start the hide grace once nothing holds the showing card and nothing is about to replace it. */
function settle(): void {
  if (target === null || onTrigger || onCard || pending !== null || hideTimer !== undefined) return;
  hideTimer = setTimeout(() => {
    hiddenAt = Date.now();
    put(null);
  }, PEEK_HIDE_MS);
}

function snapshot(rect: PeekRect): PeekRect {
  return { top: rect.top, left: rect.left, right: rect.right, bottom: rect.bottom };
}

function sameTarget(a: PeekTarget, b: PeekTarget): boolean {
  return (
    a.termId === b.termId &&
    a.side === b.side &&
    a.anchor === b.anchor &&
    a.rect.top === b.rect.top &&
    a.rect.left === b.rect.left &&
    a.rect.right === b.rect.right &&
    a.rect.bottom === b.rect.bottom
  );
}

/**
 * Ask for the card of `termId`, anchored to `rect`: its trigger is hovered or
 * focused. There is one request at a time; a new one replaces the waiting one.
 * With `anchor` (the trigger element) the box is read again when the wait
 * ends, so a scroll during the wait cannot leave the card misplaced.
 */
export function requestPeek(termId: string, rect: PeekRect, side: PeekSide = "right", anchor?: Element): void {
  if (suppressed === termId) return;
  suppressed = null;
  const next: PeekTarget = { termId, rect: snapshot(rect), side, anchor };
  if (target !== null && target.termId === termId) {
    // Back on the showing card's own trigger: it holds the card again.
    clearShow();
    clearHide();
    onTrigger = true;
    // A repeated request for what already shows keeps the snapshot reference.
    if (!sameTarget(target, next)) setTarget(next);
    return;
  }
  if (pending !== null && pending.termId === termId) {
    // Pointer and focus on the same trigger: one wait, not two.
    pending = next;
    return;
  }
  if (target === null && hiddenAt !== null && Date.now() - hiddenAt < PEEK_WARM_MS) {
    put(next);
    return;
  }
  // The showing card (if any) stays up until this request takes over or is dropped.
  clearShow();
  clearHide();
  pending = next;
  showTimer = setTimeout(
    () => {
      const due = pending;
      put(
        due !== null && due.anchor?.isConnected === true
          ? { ...due, rect: snapshot(due.anchor.getBoundingClientRect()) }
          : due,
      );
    },
    target !== null ? PEEK_SWAP_MS : PEEK_DWELL_MS,
  );
}

/**
 * The trigger was left. With a `termId`, only that terminal's request or hold
 * is dropped, so a late leave from an old trigger never hides a newer card.
 */
export function cancelPeek(termId?: string): void {
  if (termId === undefined || suppressed === termId) suppressed = null;
  if (pending !== null && (termId === undefined || pending.termId === termId)) clearShow();
  if (target !== null && (termId === undefined || target.termId === termId)) onTrigger = false;
  settle();
}

/** The pointer is on the card: it stays, and a trigger crossed on the way does not take it over. */
export function holdPeek(): void {
  if (target === null) return;
  onCard = true;
  clearShow();
  clearHide();
}

/** The pointer left the card. */
export function releasePeek(): void {
  onCard = false;
  settle();
}

/**
 * Hide at once (Escape, a press). A trigger that is still held (the showing
 * card's own, else the one waiting its turn) stays quiet until it is left:
 * only its leave lifts that, so a trigger already left (the pointer is on the
 * card) is never silenced. A dismissal is never "warm".
 */
export function dismissPeek(): void {
  if (target !== null && onTrigger) suppressed = target.termId;
  else if (pending !== null) suppressed = pending.termId;
  hiddenAt = null;
  put(null);
}

/**
 * `rect` is the trigger's box now: true when it is more than a pixel away from
 * the box the showing card is anchored to. False when no card shows.
 */
export function peekMoved(rect: PeekRect): boolean {
  if (target === null) return false;
  const was = target.rect;
  return (
    Math.abs(rect.top - was.top) > 1 ||
    Math.abs(rect.left - was.left) > 1 ||
    Math.abs(rect.right - was.right) > 1 ||
    Math.abs(rect.bottom - was.bottom) > 1
  );
}

/** Re-anchor the showing card to its trigger's new box; the terminal, side, holds and timers are untouched. */
export function movePeek(rect: PeekRect): void {
  if (target !== null) setTarget({ ...target, rect: snapshot(rect) });
}

/**
 * Hide at once: the trigger moved away from the card and is no longer held (a
 * scroll), or the card did its job (it was clicked). Not a dismissal, so
 * nothing is suppressed; and never "warm", so the next card waits out its
 * dwell and no card flashes by while a list is being scrolled.
 */
export function hidePeek(): void {
  hiddenAt = null;
  put(null);
}

export function peekTarget(): PeekTarget | null {
  return target;
}

export function __resetPeekControl(): void {
  hiddenAt = null;
  suppressed = null;
  put(null);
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
