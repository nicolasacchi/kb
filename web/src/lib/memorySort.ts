// The orders of the Memory page. The ids are the daemon's own (`?sort=` of
// GET /api/memory/recall) and the page's (`?sort=` in its address).

import type { RecallHit } from "../api/client";
import { orderUnverifiedFirst } from "./attention";

export const MEMORY_SORTS = [
  { id: "newest", label: "Newest" },
  { id: "strongest", label: "Strongest" },
  { id: "last-recalled", label: "Last given" },
  { id: "least-recalled", label: "Least given" },
  { id: "unverified", label: "Never opened by you" },
] as const;

export type MemorySort = (typeof MEMORY_SORTS)[number]["id"];

export const DEFAULT_SORT: MemorySort = "newest";

/** The order an address asks for; anything unknown is the default one. */
export function memorySortOf(param: string | null): MemorySort {
  return MEMORY_SORTS.find((s) => s.id === param)?.id ?? DEFAULT_SORT;
}

/**
 * The same orders over rows that are all here: a search and a session arrive whole, in an order of their own, which is
 * what "strongest" keeps. Equal rows stay as they came.
 */
export function orderLoaded(hits: RecallHit[], sort: MemorySort): RecallHit[] {
  switch (sort) {
    case "strongest":
      return hits;
    case "newest":
      return ascending(hits, (h) => h.age_days ?? Infinity);
    case "last-recalled":
      return ascending(hits, (h) => -(h.last_recalled_at ?? 0));
    case "least-recalled":
      return ascending(hits, (h) => h.recall_count);
    case "unverified":
      return orderUnverifiedFirst(hits);
  }
}

function ascending(hits: RecallHit[], key: (h: RecallHit) => number): RecallHit[] {
  return [...hits].sort((a, b) => {
    const [x, y] = [key(a), key(b)];
    return x === y ? 0 : x < y ? -1 : 1;
  });
}
