// CONV2 — browser-local bookmarks on Conversation turns. A bookmark is a stable
// turn id (`t-<up to 12 hex>`) under its session id: one localStorage key per
// session (`kb-term-conv-bookmarks:<sid>`, a JSON array of ids), an index key
// listing the sessions oldest-first so the 101st session evicts the oldest.
// Nothing here touches the network, TanStack or the terminal bytes, and an id
// that is no longer in the loaded rows is KEPT (ids are stable across paging
// and capture generations). A storage operation that is absent or throws falls back to an
// in-memory map for that key only; corrupt JSON reads as empty.

import { useCallback, useSyncExternalStore } from "react";

export const BM_KEY_PREFIX = "kb-term-conv-bookmarks:";
export const BM_INDEX_KEY = "kb-term-conv-bookmarks-index";
export const MAX_BOOKMARKS_PER_SESSION = 200;
export const MAX_BOOKMARK_SESSIONS = 100;

// Exactly what the server can emit (`turn_id_from_uuid`): `t-` plus the first up-to-12 hex digits of
// the uuid, in whatever case the transcript wrote it, so 1-12 digits of either case; still anchored
// and bounded (`$` without the m flag does not match before a trailing newline).
const TURN_ID = /^t-[0-9A-Fa-f]{1,12}$/;
export const isTurnId = (s: unknown): s is string => typeof s === "string" && TURN_ID.test(s);

export type ToggleResult = "added" | "removed" | "capped" | "invalid";

const EMPTY: readonly string[] = Object.freeze([]);

let storageOverride: Storage | null | undefined;
let memory = new Map<string, string | null>();
const cache = new Map<string, readonly string[]>();
const listeners = new Set<() => void>();

function storage(): Storage | null {
  if (storageOverride !== undefined) return storageOverride;
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

// Fallback is PER OPERATION: a write the storage refused lives in `memory` (a null value is a
// removal it refused) and shadows the stored value for that key only; every other key keeps
// reading and writing the real storage, so one quota error never hides what was persisted.
function kvGet(key: string): string | null {
  if (memory.has(key)) return memory.get(key) ?? null;
  const s = storage();
  if (!s) return null;
  try {
    return s.getItem(key);
  } catch {
    return null;
  }
}

function kvSet(key: string, value: string): void {
  const s = storage();
  if (s) {
    try {
      s.setItem(key, value);
      memory.delete(key);
      return;
    } catch {
      // fall through to memory
    }
  }
  memory.set(key, value);
}

function kvRemove(key: string): void {
  const s = storage();
  if (s) {
    try {
      s.removeItem(key);
      memory.delete(key);
      return;
    } catch {
      memory.set(key, null);
      return;
    }
  }
  memory.delete(key);
}

function parseIds(raw: string | null): string[] {
  if (raw === null) return [];
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(v)) return [];
  const out: string[] = [];
  for (const x of v) {
    if (isTurnId(x) && !out.includes(x)) out.push(x);
    if (out.length >= MAX_BOOKMARKS_PER_SESSION) break;
  }
  return out;
}

function readIndex(): string[] {
  const raw = kvGet(BM_INDEX_KEY);
  if (raw === null) return [];
  try {
    const v: unknown = JSON.parse(raw);
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function notify(): void {
  for (const l of Array.from(listeners)) l();
}

/** The session's bookmarked turn ids in the order they were added (stable reference until it changes). */
export function readBookmarks(sid: string): readonly string[] {
  const hit = cache.get(sid);
  if (hit) return hit;
  const ids = parseIds(kvGet(BM_KEY_PREFIX + sid));
  const out = ids.length === 0 ? EMPTY : ids;
  cache.set(sid, out);
  return out;
}

/** Add or remove one turn id; adding at the per-session cap is refused ("capped"), removing never is. */
export function toggleBookmark(sid: string, turnId: string): ToggleResult {
  if (!sid || !isTurnId(turnId)) return "invalid";
  const cur = readBookmarks(sid);
  let next: string[];
  let result: ToggleResult;
  if (cur.includes(turnId)) {
    next = cur.filter((x) => x !== turnId);
    result = "removed";
  } else {
    if (cur.length >= MAX_BOOKMARKS_PER_SESSION) return "capped";
    next = [...cur, turnId];
    result = "added";
  }
  const key = BM_KEY_PREFIX + sid;
  const index = readIndex().filter((s) => s !== sid);
  if (next.length === 0) {
    kvRemove(key);
  } else {
    kvSet(key, JSON.stringify(next));
    index.push(sid);
    while (index.length > MAX_BOOKMARK_SESSIONS) {
      const oldest = index.shift() as string;
      kvRemove(BM_KEY_PREFIX + oldest);
      cache.delete(oldest);
    }
  }
  if (index.length === 0) kvRemove(BM_INDEX_KEY);
  else kvSet(BM_INDEX_KEY, JSON.stringify(index));
  cache.set(sid, next.length === 0 ? EMPTY : next);
  notify();
  return result;
}

/** Test seam: swap the storage (undefined = the real one), drop the memory fallback and every cache. */
export function resetBookmarksForTests(s?: Storage | null): void {
  storageOverride = s;
  memory = new Map();
  cache.clear();
  notify();
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  const onStorage = (e: StorageEvent): void => {
    // Another tab wrote: forget what this one cached.
    if (e.key === null || e.key.startsWith(BM_KEY_PREFIX) || e.key === BM_INDEX_KEY) {
      cache.clear();
      cb();
    }
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(cb);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

export interface ConvBookmarks {
  ids: readonly string[];
  set: ReadonlySet<string>;
  atCap: boolean;
  toggle: (turnId: string) => ToggleResult;
}

const NO_SET: ReadonlySet<string> = new Set();
const setCache = new WeakMap<readonly string[], ReadonlySet<string>>();

/** Bookmarks of one session; `enabled` false (presumed binding, no sid) reads and writes nothing. */
export function useConvBookmarks(sid: string | undefined, enabled: boolean): ConvBookmarks {
  const live = enabled && !!sid;
  const ids = useSyncExternalStore(
    subscribe,
    () => (live ? readBookmarks(sid as string) : EMPTY),
    () => EMPTY,
  );
  let set = setCache.get(ids);
  if (!set) {
    set = ids.length === 0 ? NO_SET : new Set(ids);
    setCache.set(ids, set);
  }
  const toggle = useCallback((turnId: string): ToggleResult => (live ? toggleBookmark(sid as string, turnId) : "invalid"), [live, sid]);
  return { ids, set, atCap: ids.length >= MAX_BOOKMARKS_PER_SESSION, toggle };
}
