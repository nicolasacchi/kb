// TERMUI — the browser-local terminal prefs (labels, pins, remembered names) as
// a live value. Every reader gets the SAME object: storage is read once for the
// whole page, and again only after a write in this tab (`PREFS_EVENT`) or in
// another (`storage`), so a rename or a pin shows without a remount. A write
// that leaves the prefs as they are (the facts that are stored beside a name
// are no pref) draws nobody again. Nothing here polls or fetches.

import { useSyncExternalStore } from "react";
import type { AutoNameEntry } from "./autoName";
import type { HubPrefs } from "./termHub";
import { LABELS_KEY, NAMES_KEY, PINS_KEY, PREFS_EVENT, loadPrefs } from "./termPrefs";

/** What every reader holds; null before the first one. */
let held: HubPrefs | null = null;
/** `held` is what the storage says. Not so before the first reader and after the last one has gone. */
let fresh = false;
const listeners = new Set<() => void>();

/** All a reader sees of a name. When it was written and the facts beside it are the store's own (`termPrefs.ts`). */
function sameName(a: AutoNameEntry | undefined, b: AutoNameEntry | undefined): boolean {
  return (
    a === b ||
    (a !== undefined &&
      b !== undefined &&
      a.name === b.name &&
      a.source === b.source &&
      a.sid === b.sid &&
      a.osc === b.osc &&
      a.oscSid === b.oscSid)
  );
}

function sameRecord<V>(a: Readonly<Record<string, V>>, b: Readonly<Record<string, V>>, same: (x: V | undefined, y: V | undefined) => boolean): boolean {
  for (const k in a) if (!same(a[k], b[k])) return false;
  for (const k in b) if (!(k in a)) return false;
  return true;
}

const NO_NAMES: Readonly<Record<string, AutoNameEntry>> = {};

function samePrefs(a: HubPrefs, b: HubPrefs): boolean {
  if (a.pins.size !== b.pins.size) return false;
  for (const id of a.pins) if (!b.pins.has(id)) return false;
  return sameRecord(a.labels, b.labels, Object.is) && sameRecord(a.names ?? NO_NAMES, b.names ?? NO_NAMES, sameName);
}

function snapshot(): HubPrefs {
  if (held !== null && fresh) return held;
  const next = loadPrefs();
  if (held === null || !samePrefs(held, next)) held = next;
  fresh = true;
  return held;
}

function bump(): void {
  // Read by nobody: the next reader finds the storage as it is then.
  if (!fresh) return;
  const before = held;
  fresh = false;
  if (snapshot() === before) return;
  for (const l of [...listeners]) l();
}

function onStorage(e: StorageEvent): void {
  // A null key is `localStorage.clear()` from another tab.
  if (e.key === null || e.key === LABELS_KEY || e.key === PINS_KEY || e.key === NAMES_KEY) bump();
}

// Installed once at module load, not per subscriber: a write that lands between
// a component's render and its subscription still changes what is held.
if (typeof window !== "undefined") {
  window.addEventListener(PREFS_EVENT, bump);
  window.addEventListener("storage", onStorage);
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
    // The last reader is gone: the next one reads the storage as it is then.
    if (listeners.size === 0) fresh = false;
  };
}

export const useTermPrefs = (): HubPrefs => useSyncExternalStore(subscribe, snapshot, snapshot);
