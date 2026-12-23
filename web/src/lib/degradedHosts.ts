// BPH-A1 - the "degraded hosts" store.
//
// An app-wide host (Header, tab bar, notifications, ...) that throws is caught by its own
// boundary (components/HostBoundary.tsx), which records the failure here. App folds the
// messages into the same warnings list it already passes to the Header status popover, the
// phone tab bar's More mark and the NavSheet status row, so a degraded shell says so
// instead of failing silently. One entry per label: a host that re-throws on every
// navigation updates its entry, it never piles up.

import { useSyncExternalStore } from "react";

let entries: ReadonlyMap<string, string> = new Map();
let snapshot: readonly string[] = [];
const listeners = new Set<() => void>();

function emit() {
  snapshot = Array.from(entries, ([label, msg]) => `${label} stopped: ${msg} (reload)`);
  for (const l of listeners) l();
}

/// Record (or refresh) a degraded host. Returns true the first time a label is recorded.
export function reportDegradedHost(label: string, error: unknown): boolean {
  const raw = error instanceof Error ? error.message || error.name : String(error);
  const msg = raw.length > 160 ? `${raw.slice(0, 160)}...` : raw;
  const first = !entries.has(label);
  if (entries.get(label) === msg) return false;
  const next = new Map(entries);
  next.set(label, msg);
  entries = next;
  emit();
  return first;
}

/// A boundary recovered (navigation cleared it): drop its entry.
export function clearDegradedHost(label: string): void {
  if (!entries.has(label)) return;
  const next = new Map(entries);
  next.delete(label);
  entries = next;
  emit();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

function getSnapshot(): readonly string[] {
  return snapshot;
}

/// The warning lines, one per degraded host. Stable between changes.
export function useDegradedHosts(): readonly string[] {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/// Current lines (non-hook read, for tests).
export function peekDegradedHosts(): readonly string[] {
  return snapshot;
}

/// Test-only reset.
export function __resetDegradedHosts(): void {
  entries = new Map();
  snapshot = [];
  for (const l of listeners) l();
}
