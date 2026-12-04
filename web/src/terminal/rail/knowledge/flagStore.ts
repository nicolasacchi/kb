// KNOWACT / KNOWMIN — which memories this terminal has flagged, keyed
// `${kb}/${id}`. Held in a module-level store keyed by terminal id (read with
// useSyncExternalStore), so switching rail tabs, which unmounts the Knowledge
// tab, keeps every "Flagged" chip, and the same memory shows "Flagged" in every
// lane. Not persisted: a reload starts empty and the daemon's open-flag check
// (`findOpenFlag`) stays the authority that stops a second flag.

import { useCallback, useMemo, useSyncExternalStore } from "react";
import { useTermRail } from "../context";

export interface FlagStore {
  has: (key: string) => boolean;
  add: (key: string) => void;
}

export const flagKey = (kb: string, id: string): string => `${kb}/${id}`;

const EMPTY: ReadonlySet<string> = new Set();
const byTerm = new Map<string, ReadonlySet<string>>();
const listeners = new Set<() => void>();

function emit(): void {
  for (const l of listeners) l();
}
function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

/** Test seam: forget every flag (a module store outlives a test's render). */
export function resetFlagStore(): void {
  byTerm.clear();
  emit();
}

export function useFlagStore(): FlagStore {
  const { termId } = useTermRail();
  const keys = useSyncExternalStore(
    subscribe,
    () => byTerm.get(termId) ?? EMPTY,
    () => EMPTY,
  );
  const add = useCallback(
    (key: string) => {
      const prev = byTerm.get(termId) ?? EMPTY;
      if (prev.has(key)) return;
      byTerm.set(termId, new Set(prev).add(key));
      emit();
    },
    [termId],
  );
  return useMemo(() => ({ has: (key: string) => keys.has(key), add }), [keys, add]);
}
