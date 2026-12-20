// SNOOZE - the browser-local store behind `lib/snooze.ts`. Same posture as the hub pins (termPrefs.ts): bounded
// (MAX_SNOOZES, oldest-set evicted), keyed by ids that pass the sid grammar, and every storage failure (private
// mode, quota, corrupt JSON) degrades to "no snoozes" instead of throwing. Nothing here reaches the daemon.

import { useSyncExternalStore } from "react";
import { isSnoozeSid, type SnoozeEntry } from "./snooze";

export const SNOOZE_KEY = "kb-session-snoozes";
export const MAX_SNOOZES = 64;

const EMPTY: readonly SnoozeEntry[] = Object.freeze([]);

function storage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function clean(v: unknown): SnoozeEntry[] {
  if (!Array.isArray(v)) return [];
  const seen = new Set<string>();
  const out: SnoozeEntry[] = [];
  for (const e of v) {
    if (typeof e !== "object" || e === null) continue;
    const o = e as Record<string, unknown>;
    if (!isSnoozeSid(o.sid) || seen.has(o.sid)) continue;
    if (o.wake !== "time" && o.wake !== "change") continue;
    if (typeof o.baseline !== "string" || typeof o.at !== "number" || !Number.isFinite(o.at)) continue;
    const until = o.until;
    if (until !== null && (typeof until !== "number" || !Number.isFinite(until))) continue;
    seen.add(o.sid);
    out.push({ sid: o.sid, until, wake: o.wake, baseline: o.baseline, at: o.at });
  }
  return out.slice(-MAX_SNOOZES);
}

function readStorage(): readonly SnoozeEntry[] {
  const s = storage();
  if (s === null) return EMPTY;
  try {
    const raw = s.getItem(SNOOZE_KEY);
    if (raw === null) return EMPTY;
    const v = clean(JSON.parse(raw) as unknown);
    return v.length === 0 ? EMPTY : v;
  } catch {
    return EMPTY;
  }
}

let cache: readonly SnoozeEntry[] | null = null;
const listeners = new Set<() => void>();

export function peekSnoozes(): readonly SnoozeEntry[] {
  if (cache === null) cache = readStorage();
  return cache;
}

function commit(next: readonly SnoozeEntry[]): void {
  const n = next.length === 0 ? EMPTY : next;
  cache = n;
  const s = storage();
  if (s !== null) {
    try {
      if (n.length === 0) s.removeItem(SNOOZE_KEY);
      else s.setItem(SNOOZE_KEY, JSON.stringify(n));
    } catch {
      // quota / private mode: a snooze is a convenience, never an error (it still holds in memory).
    }
  }
  for (const l of listeners) l();
}

/** Snooze a session (replacing any earlier snooze of it). An invalid sid is ignored. */
export function addSnooze(entry: SnoozeEntry): void {
  if (!isSnoozeSid(entry.sid)) return;
  const rest = peekSnoozes().filter((e) => e.sid !== entry.sid);
  commit([...rest, entry].slice(-MAX_SNOOZES));
}

export function removeSnooze(sid: string): void {
  const cur = peekSnoozes();
  if (!cur.some((e) => e.sid === sid)) return;
  commit(cur.filter((e) => e.sid !== sid));
}

/** Keep only the entries `keep` accepts; a no-change call writes nothing and notifies nobody. */
export function pruneSnoozes(keep: (e: SnoozeEntry) => boolean): void {
  const cur = peekSnoozes();
  const next = cur.filter(keep);
  if (next.length !== cur.length) commit(next);
}

/** Test seam: forget the in-memory copy so the next read goes to storage. */
export function __resetSnoozes(): void {
  cache = null;
  for (const l of listeners) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  const onStorage = (ev: StorageEvent) => {
    if (ev.key !== null && ev.key !== SNOOZE_KEY) return;
    cache = null;
    l();
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(l);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

export function useSnoozes(): readonly SnoozeEntry[] {
  return useSyncExternalStore(subscribe, peekSnoozes, () => EMPTY);
}
