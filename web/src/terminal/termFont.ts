// TERMFONT — the text size the terminal's grid is planned at.
//
// One browser-wide number, in whole px: every "Fit to window", automatic or
// clicked, plans the grid so that the terminal shows this size, and the font
// fit never caps below it. It is a reading preference of this browser, not of
// a terminal: nothing here reaches the daemon. Bounded (TERM_FONT_MIN to
// TERM_FONT_MAX; anything else reads as the default) and never throwing: a
// storage failure (private mode, quota, a corrupt value) degrades to the
// default. Every change, from this tab or another, raises TERM_FONT_EVENT on
// the window, so open panels re-read.

import { useSyncExternalStore } from "react";

export type StorageLike = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export const TERM_FONT_KEY = "kb-term-font";
export const TERM_FONT_MIN = 9;
export const TERM_FONT_MAX = 24;
export const TERM_FONT_DEFAULT = 14;
/** Window event raised after every change of the stored size (a write here, or another tab's). */
export const TERM_FONT_EVENT = "kb-term-font";

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** A size as it may be used: a whole px inside the bounds, else the default. */
export function cleanTermFont(value: unknown): number {
  const n = typeof value === "string" && /^\d{1,3}$/.test(value) ? Number(value) : value;
  return typeof n === "number" && Number.isInteger(n) && n >= TERM_FONT_MIN && n <= TERM_FONT_MAX ? n : TERM_FONT_DEFAULT;
}

/** The size one step away, held at the bounds. */
export function stepTermFont(px: number, dir: 1 | -1): number {
  return Math.min(TERM_FONT_MAX, Math.max(TERM_FONT_MIN, cleanTermFont(px) + dir));
}

function readStore(store: StorageLike | null): number {
  if (store === null) return TERM_FONT_DEFAULT;
  try {
    return cleanTermFont(store.getItem(TERM_FONT_KEY));
  } catch {
    return TERM_FONT_DEFAULT;
  }
}

// The size as last read, so a fit that measures on every frame does not parse storage each time.
// Dropped by every change this tab hears; `watching` is the one listener for other tabs' writes.
let cached: number | null = null;
let watching = false;

function watch(): void {
  if (watching || typeof window === "undefined") return;
  watching = true;
  window.addEventListener("storage", (e: StorageEvent) => {
    // A null key is `clear()`.
    if (e.key !== null && e.key !== TERM_FONT_KEY) return;
    cached = null;
    window.dispatchEvent(new Event(TERM_FONT_EVENT));
  });
}

/** The stored size. With a `store` it is read from that store, uncached (tests). */
export function readTermFont(store?: StorageLike | null): number {
  if (store !== undefined) return readStore(store);
  watch();
  if (cached === null) cached = readStore(defaultStore());
  return cached;
}

/** Store a size (the default is stored as "nothing stored"). True when the store took the write. */
export function writeTermFont(px: number, store: StorageLike | null = defaultStore()): boolean {
  const clean = cleanTermFont(px);
  if (store === null) return false;
  try {
    if (clean === TERM_FONT_DEFAULT) store.removeItem(TERM_FONT_KEY);
    else store.setItem(TERM_FONT_KEY, String(clean));
  } catch {
    // quota / private mode: the size is a convenience, never an error.
    return false;
  }
  cached = null;
  if (typeof window !== "undefined") window.dispatchEvent(new Event(TERM_FONT_EVENT));
  return true;
}

function subscribe(onChange: () => void): () => void {
  watch();
  window.addEventListener(TERM_FONT_EVENT, onChange);
  return () => window.removeEventListener(TERM_FONT_EVENT, onChange);
}

/** The stored size, live in this tab and across tabs. */
export function useTermFont(): number {
  return useSyncExternalStore(
    subscribe,
    () => readTermFont(),
    () => TERM_FONT_DEFAULT,
  );
}

/** Test seam: forget the size last read. */
export function __resetTermFont(): void {
  cached = null;
}
