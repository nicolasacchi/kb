// "Not now" on the Memory page: a question about a memory stays away for 30 days, in this browser only. It is bounded,
// and a storage that fails (private mode, quota, corrupt JSON) means the choice lasts until the page goes away.
// Nothing here reaches the daemon, and it ranks nothing: no other module of lib/ may name it (what is put off is
// hidden, never scored).

import { useSyncExternalStore } from "react";

export const LATER_KEY = "kb-memory-later";
export const LATER_DAYS = 30;
/** The oldest choices leave first. */
export const MAX_LATER = 300;

const DAY_MS = 86_400_000;

type Later = { key: string; until: number };

const NONE: readonly Later[] = Object.freeze([]);

function read(): readonly Later[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(LATER_KEY) ?? "[]");
    if (!Array.isArray(stored)) return NONE;
    return stored
      .filter((e): e is Later => typeof e?.key === "string" && Number.isFinite(e?.until))
      .slice(-MAX_LATER);
  } catch {
    return NONE;
  }
}

let cache: readonly Later[] | null = null;
const listeners = new Set<() => void>();
const peek = () => (cache ??= read());
const tell = () => {
  for (const l of listeners) l();
};

/** Leaves the question `key` out for LATER_DAYS. */
export function putOff(key: string, nowMs: number = Date.now()): void {
  const kept = peek().filter((e) => e.key !== key && e.until > nowMs);
  cache = [...kept, { key, until: nowMs + LATER_DAYS * DAY_MS }].slice(-MAX_LATER);
  try {
    localStorage.setItem(LATER_KEY, JSON.stringify(cache));
  } catch {
    // It still holds in memory.
  }
  tell();
}

export function isPutOff(list: readonly Later[], key: string, nowMs: number = Date.now()): boolean {
  return list.some((e) => e.key === key && e.until > nowMs);
}

/** Test seam: the next read goes to storage. */
export function __resetLater(): void {
  cache = null;
  tell();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  const onStorage = (e: StorageEvent) => {
    if (e.key !== null && e.key !== LATER_KEY) return;
    cache = null;
    l();
  };
  window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(l);
    window.removeEventListener("storage", onStorage);
  };
}

export function usePutOff(): readonly Later[] {
  return useSyncExternalStore(subscribe, peek, () => NONE);
}
