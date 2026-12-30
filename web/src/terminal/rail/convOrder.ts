// Which end of the Conversation tab stands on top: the newest turn (nothing
// stored) or the oldest. A choice of this browser, `kb-term-conv-order`, the same
// in every open tab. The held rows stay ordered by `n` (convPages.ts): the order
// is turned over here, for what is drawn, and nowhere else.

import { useSyncExternalStore } from "react";

export type ConvOrder = "newest" | "oldest";
export const CONV_ORDER_KEY = "kb-term-conv-order";

/**
 * `items`, which come oldest first, in the order they are drawn. An item without an
 * ordinal has no place in time (a noted turn that is not loaded): it stays last.
 */
export function inOrder<T extends { readonly n: number | null }>(items: readonly T[], order: ConvOrder): readonly T[] {
  if (order === "oldest") return items;
  return [...items.filter((x) => x.n !== null).reverse(), ...items.filter((x) => x.n === null)];
}

/** The edge of the list at which the newest, or the oldest, turn stands. */
export function edgeOf(end: ConvOrder, order: ConvOrder): "top" | "bottom" {
  return end === order ? "top" : "bottom";
}

const listeners = new Set<() => void>();
/** The choice while the storage refuses to keep it. */
let unkept: ConvOrder | null = null;

export function readConvOrder(): ConvOrder {
  if (unkept !== null) return unkept;
  try {
    return window.localStorage.getItem(CONV_ORDER_KEY) === "oldest" ? "oldest" : "newest";
  } catch {
    return "newest";
  }
}

export function setConvOrder(order: ConvOrder): void {
  try {
    if (order === "newest") window.localStorage.removeItem(CONV_ORDER_KEY);
    else window.localStorage.setItem(CONV_ORDER_KEY, order);
    unkept = null;
  } catch {
    unkept = order;
  }
  for (const fn of [...listeners]) fn();
}

function subscribe(fn: () => void): () => void {
  const onStorage = (e: StorageEvent): void => {
    if (e.key === null || e.key === CONV_ORDER_KEY) fn();
  };
  listeners.add(fn);
  window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(fn);
    window.removeEventListener("storage", onStorage);
  };
}

export function useConvOrder(): ConvOrder {
  return useSyncExternalStore(subscribe, readConvOrder, () => "newest");
}
