// How many repositories are being fetched, or ask to be looked at. The number rides on the list of terminals
// (`api/terms.ts` publishes it here), so a page asks about them only when there is one.

import { useSyncExternalStore } from "react";

let count = 0;
const listeners = new Set<() => void>();

export function setClonesCount(next: number): void {
  if (next === count) return;
  count = next;
  listeners.forEach((l) => l());
}

const subscribe = (l: () => void): (() => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

export const useClonesCount = (): number => useSyncExternalStore(subscribe, () => count, () => count);
