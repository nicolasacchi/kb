// CONV3 — browser-local notes on Conversation turns, the sibling of CONV2's
// bookmarks and under the SAME privacy rule: a note never leaves the browser
// (no network, no TanStack, nothing from or to the terminal bytes). One
// localStorage key per session (`kb-term-conv-notes:<sid>`, a JSON object
// `{turnId: text}`), an index key listing the sessions oldest-first so the 101st
// session evicts the oldest. Notes are bounded (280 chars each, 100 per session,
// 100 sessions); a note on a turn that is no longer in the loaded rows is KEPT
// (turn ids are stable across paging and capture generations). A storage
// operation that is absent or throws falls back to an in-memory map for that key
// only; corrupt JSON reads as empty.

import { useCallback, useSyncExternalStore } from "react";
import { isTurnId } from "./convBookmarks";

export const NOTE_KEY_PREFIX = "kb-term-conv-notes:";
export const NOTE_INDEX_KEY = "kb-term-conv-notes-index";
export const MAX_NOTE_CHARS = 280;
export const MAX_NOTES_PER_SESSION = 100;
export const MAX_NOTE_SESSIONS = 100;

export type Notes = Readonly<Record<string, string>>;
export type NoteResult = "saved" | "deleted" | "too-long" | "capped" | "invalid";

const EMPTY: Notes = Object.freeze({});

let storageOverride: Storage | null | undefined;
let memory = new Map<string, string | null>();
const cache = new Map<string, Notes>();
const listeners = new Set<() => void>();

function storage(): Storage | null {
  if (storageOverride !== undefined) return storageOverride;
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

// Per-operation fallback: a write the storage refused lives in `memory` (a null value is a removal
// it refused) and shadows the stored value for that key only.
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

/**
 * The text a note is stored as: tabs/newlines become spaces, every other control character is
 * dropped, the ends are trimmed. Pure; the length bound is checked by the caller.
 */
export function cleanNote(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\t\r\n]+/g, " ").replace(/[\u0000-\u001f\u007f-\u009f]/g, "").trim();
}

function parseNotes(raw: string | null): Notes {
  if (raw === null) return EMPTY;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return EMPTY;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return EMPTY;
  const out: Record<string, string> = {};
  let n = 0;
  for (const [k, t] of Object.entries(v as Record<string, unknown>)) {
    if (!isTurnId(k) || typeof t !== "string") continue;
    const clean = cleanNote(t);
    if (clean === "" || clean.length > MAX_NOTE_CHARS) continue;
    out[k] = clean;
    n += 1;
    if (n >= MAX_NOTES_PER_SESSION) break;
  }
  return n === 0 ? EMPTY : out;
}

function readIndex(): string[] {
  const raw = kvGet(NOTE_INDEX_KEY);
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

/** The session's notes by turn id (stable reference until it changes). */
export function readNotes(sid: string): Notes {
  const hit = cache.get(sid);
  if (hit) return hit;
  const notes = parseNotes(kvGet(NOTE_KEY_PREFIX + sid));
  cache.set(sid, notes);
  return notes;
}

function commit(sid: string, next: Record<string, string>): void {
  const key = NOTE_KEY_PREFIX + sid;
  const index = readIndex().filter((s) => s !== sid);
  const count = Object.keys(next).length;
  if (count === 0) {
    kvRemove(key);
  } else {
    kvSet(key, JSON.stringify(next));
    index.push(sid);
    while (index.length > MAX_NOTE_SESSIONS) {
      const oldest = index.shift() as string;
      kvRemove(NOTE_KEY_PREFIX + oldest);
      cache.delete(oldest);
    }
  }
  if (index.length === 0) kvRemove(NOTE_INDEX_KEY);
  else kvSet(NOTE_INDEX_KEY, JSON.stringify(index));
  cache.set(sid, count === 0 ? EMPTY : next);
  notify();
}

/**
 * Save the note of one turn. Empty text deletes it; text over 280 chars is refused ("too-long")
 * and a new note past the per-session cap is refused ("capped"); editing an existing note at the
 * cap is fine.
 */
export function setNote(sid: string, turnId: string, text: string): NoteResult {
  if (!sid || !isTurnId(turnId)) return "invalid";
  const clean = cleanNote(text);
  if (clean === "") return deleteNote(sid, turnId);
  if (clean.length > MAX_NOTE_CHARS) return "too-long";
  const cur = readNotes(sid);
  const had = Object.prototype.hasOwnProperty.call(cur, turnId);
  if (!had && Object.keys(cur).length >= MAX_NOTES_PER_SESSION) return "capped";
  if (had && cur[turnId] === clean) return "saved";
  commit(sid, { ...cur, [turnId]: clean });
  return "saved";
}

/** Remove one turn's note; a no-op (and no storage write) when there is none. */
export function deleteNote(sid: string, turnId: string): NoteResult {
  if (!sid || !isTurnId(turnId)) return "invalid";
  const cur = readNotes(sid);
  if (!Object.prototype.hasOwnProperty.call(cur, turnId)) return "deleted";
  const next = { ...cur };
  delete next[turnId];
  commit(sid, next);
  return "deleted";
}

/** Test seam: swap the storage (undefined = the real one), drop the memory fallback and every cache. */
export function resetNotesForTests(s?: Storage | null): void {
  storageOverride = s;
  memory = new Map();
  cache.clear();
  notify();
}

function subscribe(cb: () => void): () => void {
  listeners.add(cb);
  const onStorage = (e: StorageEvent): void => {
    // Another tab wrote: forget what this one cached.
    if (e.key === null || e.key.startsWith(NOTE_KEY_PREFIX) || e.key === NOTE_INDEX_KEY) {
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

export interface ConvNotes {
  notes: Notes;
  /** Turn ids that carry a note. */
  ids: readonly string[];
  count: number;
  atCap: boolean;
  save: (turnId: string, text: string) => NoteResult;
  remove: (turnId: string) => void;
}

const NO_IDS: readonly string[] = Object.freeze([]);
const idsCache = new WeakMap<Notes, readonly string[]>();

/** Notes of one session; `enabled` false (presumed binding, no sid) reads and writes nothing. */
export function useConvNotes(sid: string | undefined, enabled: boolean): ConvNotes {
  const live = enabled && !!sid;
  const notes = useSyncExternalStore(
    subscribe,
    () => (live ? readNotes(sid as string) : EMPTY),
    () => EMPTY,
  );
  let ids = idsCache.get(notes);
  if (!ids) {
    const keys = Object.keys(notes);
    ids = keys.length === 0 ? NO_IDS : keys;
    idsCache.set(notes, ids);
  }
  const save = useCallback((turnId: string, text: string): NoteResult => (live ? setNote(sid as string, turnId, text) : "invalid"), [live, sid]);
  const remove = useCallback(
    (turnId: string): void => {
      if (live) deleteNote(sid as string, turnId);
    },
    [live, sid],
  );
  return { notes, ids, count: ids.length, atCap: ids.length >= MAX_NOTES_PER_SESSION, save, remove };
}
