// The three sizes of the left column, for the places that change it from elsewhere on the page (the list of
// terminals, the command palette). The column says here what the next size is and how to go there; with no column on
// the page there is nothing.

import { useSyncExternalStore } from "react";

export interface ColumnSize {
  /** "small", "medium" or "large": the size `go` leads to. */
  next: string;
  go: () => void;
}

let now: ColumnSize | null = null;
const readers = new Set<() => void>();

/** The column on the page says what it has; null when it goes. */
export function publishColumnSize(size: ColumnSize | null): void {
  if (size === now) return;
  now = size;
  for (const r of [...readers]) r();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

export const useColumnSize = (): ColumnSize | null => useSyncExternalStore(subscribe, () => now);

/** What every control that changes the size is called. */
export const sizeLabel = (next: string): string => `Make the left column ${next}`;
