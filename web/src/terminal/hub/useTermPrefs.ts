// TERMUI — the browser-local terminal prefs (labels, pins, remembered names) as
// a live value. One window listener for the whole app bumps a revision on a
// write in this tab (`PREFS_EVENT`) or in another (`storage`); each hook
// instance re-reads storage only when that revision moves, so a rename or a
// pin shows without a remount. Nothing here polls or fetches.

import { useMemo, useSyncExternalStore } from "react";
import type { HubPrefs } from "./termHub";
import { LABELS_KEY, NAMES_KEY, PINS_KEY, PREFS_EVENT, loadPrefs } from "./termPrefs";

let rev = 0;
const listeners = new Set<() => void>();

function bump(): void {
  rev += 1;
  for (const l of listeners) l();
}

function onStorage(e: StorageEvent): void {
  // A null key is `localStorage.clear()` from another tab.
  if (e.key === null || e.key === LABELS_KEY || e.key === PINS_KEY || e.key === NAMES_KEY) bump();
}

// Installed once at module load, not per subscriber: a write that lands between
// a component's render and its subscription still moves the revision.
if (typeof window !== "undefined") {
  window.addEventListener(PREFS_EVENT, bump);
  window.addEventListener("storage", onStorage);
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

const getRev = (): number => rev;

export function useTermPrefs(): HubPrefs {
  const r = useSyncExternalStore(subscribe, getRev, getRev);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `r` is the re-read trigger
  return useMemo(() => loadPrefs(), [r]);
}
