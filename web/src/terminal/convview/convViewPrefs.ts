// CVTRIG - browser-local Conversation view preferences.
//
// Modelled on hub/termPrefs.ts: every store is bounded, ids must pass the id
// grammar, and every storage failure (private mode, quota, corrupt JSON)
// degrades to "no prefs" instead of throwing. Terminal ids are runner-ephemeral
// so nothing here roams or reaches the daemon. `kb-term-convview-kinds` is an
// opaque string record: the collapse-by-kind vocabulary belongs to the kinds
// module, not to this one.

import { useSyncExternalStore } from "react";
import type { StorageLike } from "../hub/termPrefs";

export type { StorageLike };

export const RAW_KEY = "kb-term-convview-raw";
export const KINDS_KEY = "kb-term-convview-kinds";
export const STRIP_KEY = "kb-term-convview-strip";
export const HINT_SEEN_KEY = "kb-term-convview-hint-seen";
export const FOLD_WORK_KEY = "kb-term-convview-foldwork";

export const MAX_RAW = 64;
export const MAX_KINDS = 64;
export const MAX_KIND_CHARS = 32;
export const MIN_STRIP_PREF = 4;
export const MAX_STRIP_PREF = 200;

const ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;
const KIND_KEY_RE = /^[a-z0-9][a-z0-9_.-]{0,31}$/i;

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function readJson(store: StorageLike | null, key: string): unknown {
  if (store === null) return null;
  try {
    const raw = store.getItem(key);
    return raw === null ? null : (JSON.parse(raw) as unknown);
  } catch {
    return null;
  }
}

function writeRaw(store: StorageLike | null, key: string, value: string | null): void {
  if (store === null) return;
  try {
    if (value === null) store.removeItem(key);
    else store.setItem(key, value);
  } catch {
    // quota / private mode: prefs are a convenience, never an error.
  }
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Ids with the Raw toggle on, oldest first. */
function readRawIds(store: StorageLike | null): string[] {
  const v = readJson(store, RAW_KEY);
  if (!isRecord(v)) return [];
  const out: string[] = [];
  for (const [id, on] of Object.entries(v)) {
    if (on === true && ID_RE.test(id)) out.push(id);
  }
  return out.slice(-MAX_RAW);
}

export function getRaw(id: string, store: StorageLike | null = defaultStore()): boolean {
  return typeof id === "string" && ID_RE.test(id) && readRawIds(store).includes(id);
}

/** Set/clear the Raw toggle for a terminal. An id outside the grammar is ignored; the oldest is evicted past MAX_RAW. */
export function setRaw(id: string, on: boolean, store: StorageLike | null = defaultStore()): void {
  if (typeof id !== "string" || !ID_RE.test(id)) return;
  const ids = readRawIds(store).filter((k) => k !== id);
  if (on) ids.push(id);
  const kept = ids.slice(-MAX_RAW);
  writeRaw(store, RAW_KEY, kept.length === 0 ? null : JSON.stringify(Object.fromEntries(kept.map((k) => [k, true]))));
}

export function getKinds(store: StorageLike | null = defaultStore()): Record<string, string> {
  const v = readJson(store, KINDS_KEY);
  if (!isRecord(v)) return {};
  const out: Record<string, string> = {};
  let n = 0;
  for (const [k, val] of Object.entries(v)) {
    if (n >= MAX_KINDS) break;
    if (!KIND_KEY_RE.test(k) || typeof val !== "string" || val.length === 0 || val.length > MAX_KIND_CHARS) continue;
    out[k] = val;
    n += 1;
  }
  return out;
}

/** Replace the kinds record; invalid entries are dropped, an empty result removes the key. */
export function setKinds(kinds: Record<string, string>, store: StorageLike | null = defaultStore()): void {
  const clean: Record<string, string> = {};
  let n = 0;
  for (const [k, val] of Object.entries(kinds)) {
    if (n >= MAX_KINDS) break;
    if (!KIND_KEY_RE.test(k) || typeof val !== "string" || val.length === 0 || val.length > MAX_KIND_CHARS) continue;
    clean[k] = val;
    n += 1;
  }
  writeRaw(store, KINDS_KEY, n === 0 ? null : JSON.stringify(clean));
}

/** The remembered strip height in rows (a finite integer 4..200), else null. */
export function getStrip(store: StorageLike | null = defaultStore()): number | null {
  const v = readJson(store, STRIP_KEY);
  return typeof v === "number" && Number.isInteger(v) && v >= MIN_STRIP_PREF && v <= MAX_STRIP_PREF ? v : null;
}

export function setStrip(rows: number | null, store: StorageLike | null = defaultStore()): void {
  if (rows === null) return writeRaw(store, STRIP_KEY, null);
  if (!Number.isFinite(rows)) return;
  const n = Math.round(rows);
  if (n < MIN_STRIP_PREF || n > MAX_STRIP_PREF) return;
  writeRaw(store, STRIP_KEY, JSON.stringify(n));
}

export function getHintSeen(store: StorageLike | null = defaultStore()): boolean {
  return readJson(store, HINT_SEEN_KEY) === true;
}

export function setHintSeen(seen: boolean, store: StorageLike | null = defaultStore()): void {
  writeRaw(store, HINT_SEEN_KEY, seen ? "true" : null);
}

/**
 * CVRICH1: the desktop work fold. On unless a stored `false` says otherwise, so an absent key, a
 * corrupt value and a storage that cannot be read all keep the default.
 */
export function getFoldWork(store: StorageLike | null = defaultStore()): boolean {
  return readJson(store, FOLD_WORK_KEY) !== false;
}

/** Only the non-default is stored: turning the fold back on removes the key. */
export function setFoldWork(on: boolean, store: StorageLike | null = defaultStore()): void {
  writeRaw(store, FOLD_WORK_KEY, on ? null : "false");
}

export interface ConvViewPrefs {
  raw: ReadonlySet<string>;
  kinds: Readonly<Record<string, string>>;
  strip: number | null;
  hintSeen: boolean;
  foldWork: boolean;
}

export function loadPrefs(store: StorageLike | null = defaultStore()): ConvViewPrefs {
  try {
    return {
      raw: new Set(readRawIds(store)),
      kinds: getKinds(store),
      strip: getStrip(store),
      hintSeen: getHintSeen(store),
      foldWork: getFoldWork(store),
    };
  } catch {
    return { raw: new Set(), kinds: {}, strip: null, hintSeen: false, foldWork: true };
  }
}

function sameSet(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
  if (a.size !== b.size) return false;
  for (const x of a) if (!b.has(x)) return false;
  return true;
}

function samePrefs(a: ConvViewPrefs, b: ConvViewPrefs): boolean {
  if (a.strip !== b.strip || a.hintSeen !== b.hintSeen || a.foldWork !== b.foldWork || !sameSet(a.raw, b.raw)) return false;
  const ka = Object.keys(a.kinds);
  if (ka.length !== Object.keys(b.kinds).length) return false;
  return ka.every((k) => a.kinds[k] === b.kinds[k]);
}

// A live store over the default storage: the snapshot object is cached and only
// replaced when the stored values actually changed, so useSyncExternalStore
// never sees a fresh identity for an unchanged read.
let snapshot: ConvViewPrefs | null = null;
const listeners = new Set<() => void>();

function refresh(): void {
  const next = loadPrefs();
  if (snapshot !== null && samePrefs(snapshot, next)) return;
  snapshot = next;
  for (const l of listeners) l();
}

export function getPrefsSnapshot(): ConvViewPrefs {
  if (snapshot === null) snapshot = loadPrefs();
  return snapshot;
}

/** Write through the default storage and notify subscribers. */
export const prefs = {
  setRaw(id: string, on: boolean): void {
    setRaw(id, on);
    refresh();
  },
  setKinds(kinds: Record<string, string>): void {
    setKinds(kinds);
    refresh();
  },
  setStrip(rows: number | null): void {
    setStrip(rows);
    refresh();
  },
  setHintSeen(seen: boolean): void {
    setHintSeen(seen);
    refresh();
  },
  setFoldWork(on: boolean): void {
    setFoldWork(on);
    refresh();
  },
};

const OWN_KEYS: readonly string[] = [RAW_KEY, KINDS_KEY, STRIP_KEY, HINT_SEEN_KEY, FOLD_WORK_KEY];

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  const onStorage = (e: StorageEvent): void => {
    // key === null: storage.clear() from another tab.
    if (e.key === null || OWN_KEYS.includes(e.key)) refresh();
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(cb);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

const SERVER: ConvViewPrefs = { raw: new Set(), kinds: {}, strip: null, hintSeen: false, foldWork: true };

/** The prefs, live across tabs. */
export function useConvViewPrefs(): ConvViewPrefs {
  return useSyncExternalStore(subscribe, getPrefsSnapshot, () => SERVER);
}

/** Test seam: drop the cached snapshot. */
export function resetPrefsSnapshotForTests(): void {
  snapshot = null;
}
