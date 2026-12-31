// CVTRIG - browser-local Conversation view preferences.
//
// Modelled on hub/termPrefs.ts: every store is bounded, ids must pass the id
// grammar, and every storage failure (private mode, quota, corrupt JSON)
// degrades to "no prefs" instead of throwing. Nothing here roams or reaches the
// daemon. `kb-term-convview-kinds` is an opaque string record: the
// collapse-by-kind vocabulary belongs to the kinds module, not to this one.

import { useSyncExternalStore } from "react";
import type { StorageLike } from "../hub/termPrefs";
import { MAX_CH, MIN_CH, READING, sameWidth, type ConvWidth } from "./convWidth";
import { READER_FONT_MAX, READER_FONT_MIN } from "./readerFont";

export type { StorageLike };

export const KINDS_KEY = "kb-term-convview-kinds";
export const STRIP_KEY = "kb-term-convview-strip";
export const FOLD_WORK_KEY = "kb-term-convview-foldwork";
export const FONT_KEY = "kb-term-convview-font";
export const FULL_KEY = "kb-term-convview-full";
export const WIDTH_KEY = "kb-term-convview-width";

export const MAX_KINDS = 64;
export const MAX_KIND_CHARS = 32;
export const MIN_STRIP_PREF = 4;
export const MAX_STRIP_PREF = 200;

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

/** The chosen text size in whole px, or null = the terminal's own size. */
export function getFont(store: StorageLike | null = defaultStore()): number | null {
  const v = readJson(store, FONT_KEY);
  return typeof v === "number" && Number.isInteger(v) && v >= READER_FONT_MIN && v <= READER_FONT_MAX ? v : null;
}

export function setFont(px: number | null, store: StorageLike | null = defaultStore()): void {
  if (px !== null && !(Number.isInteger(px) && px >= READER_FONT_MIN && px <= READER_FONT_MAX)) return;
  writeRaw(store, FONT_KEY, px === null ? null : String(px));
}

const isWidth = (ch: unknown): ch is number => typeof ch === "number" && ch >= MIN_CH && ch <= MAX_CH;

/** How wide the desktop reader's text is. Absent, or not a width = the reading width. */
export function getWidth(store: StorageLike | null = defaultStore()): ConvWidth {
  const v = readJson(store, WIDTH_KEY);
  if (!isRecord(v)) return READING;
  const { ch, full } = v;
  return isWidth(ch) ? { ch, full: full === true } : READING;
}

/** Only the non-default is stored: the reading width removes the key. */
export function setWidth(w: ConvWidth, store: StorageLike | null = defaultStore()): void {
  if (!isWidth(w.ch)) return;
  writeRaw(store, WIDTH_KEY, sameWidth(w, READING) ? null : JSON.stringify({ ch: w.ch, full: w.full }));
}

/**
 * Whether the desktop reader opens over the whole window (the default) or in the pane. Read when it
 * opens and written when the reader switches; not part of the live snapshot, so a choice made in one
 * tab never moves an open reader in another.
 */
export function getFull(store: StorageLike | null = defaultStore()): boolean {
  return readJson(store, FULL_KEY) !== 0;
}

export function setFull(full: boolean, store: StorageLike | null = defaultStore()): void {
  writeRaw(store, FULL_KEY, full ? "1" : "0");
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
  kinds: Readonly<Record<string, string>>;
  strip: number | null;
  foldWork: boolean;
  font: number | null;
  width: ConvWidth;
}

export function loadPrefs(store: StorageLike | null = defaultStore()): ConvViewPrefs {
  return { kinds: getKinds(store), strip: getStrip(store), foldWork: getFoldWork(store), font: getFont(store), width: getWidth(store) };
}

function samePrefs(a: ConvViewPrefs, b: ConvViewPrefs): boolean {
  if (a.strip !== b.strip || a.foldWork !== b.foldWork || a.font !== b.font || !sameWidth(a.width, b.width)) return false;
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
  setKinds(kinds: Record<string, string>): void {
    setKinds(kinds);
    refresh();
  },
  setStrip(rows: number | null): void {
    setStrip(rows);
    refresh();
  },
  setFont(px: number | null): void {
    setFont(px);
    refresh();
  },
  setWidth(w: ConvWidth): void {
    setWidth(w);
    refresh();
  },
  setFoldWork(on: boolean): void {
    setFoldWork(on);
    refresh();
  },
};

const OWN_KEYS: readonly string[] = [KINDS_KEY, STRIP_KEY, FOLD_WORK_KEY, FONT_KEY, WIDTH_KEY];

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

const SERVER: ConvViewPrefs = { kinds: {}, strip: null, foldWork: true, font: null, width: READING };

/** The prefs, live across tabs. */
export function useConvViewPrefs(): ConvViewPrefs {
  return useSyncExternalStore(subscribe, getPrefsSnapshot, () => SERVER);
}

/** Test seam: drop the cached snapshot. */
export function resetPrefsSnapshotForTests(): void {
  snapshot = null;
}
