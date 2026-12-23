// When the operator last LOOKED at a session, and what is new since then.
//
// Looked at: the page is visible, its window has the keyboard, the terminal's pane is not under another one's
// full screen, and what shows stands at its end: the conversation's newest turn while the Conversation view is
// open, else the terminal's last line. Looking ends with any of these; that moment and the newest turn the
// conversation showed then are the session's MARK.
//
// A visit is the time the terminal is in front of the operator, wherever they scroll meanwhile. It keeps the mark
// it began with, so the line "New since you looked" stays where it is while the mark moves on.
//
// Marks are kept in this browser (`kb-term-looked`), per session, the most recent MAX_LOOKED of them: a moment and
// a turn's id, never text. Without storage nothing is remembered and nothing is new. A terminal bound only by its
// folder has no mark: its session is a guess.

import { useEffect, useRef, useSyncExternalStore } from "react";
import { onCover } from "./coverPage";
import { isTurnId } from "./rail/convBookmarks";
import { paneCovered } from "./split/splitPage";

export const LOOKED_KEY = "kb-term-looked";
export const MAX_LOOKED = 200;
// The grammar of the snooze store's session ids (lib/snooze.ts).
const SID_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

export interface LookedMark {
  /** Epoch milliseconds. */
  readonly at: number;
  /** The newest turn the conversation showed; null when the terminal's own screen was looked at. */
  readonly turn: string | null;
}

export interface Visit {
  /** The mark when the visit began; null on the first visit ever. */
  readonly from: LookedMark | null;
  /** Epoch milliseconds. */
  readonly start: number;
}

const listeners = new Set<() => void>();
function notify(): void {
  for (const fn of [...listeners]) fn();
}

// ----------------------------------------------------------------- the marks

let raw: string | null = null;
let marks: ReadonlyMap<string, LookedMark> = new Map();

function parse(text: string | null): Map<string, LookedMark> {
  const out = new Map<string, LookedMark>();
  let v: unknown = null;
  try {
    if (text !== null) v = JSON.parse(text);
  } catch {
    return out;
  }
  if (!Array.isArray(v)) return out;
  for (const e of v as unknown[]) {
    if (!Array.isArray(e)) continue;
    const [sid, at, turn] = e as unknown[];
    if (typeof sid !== "string" || !SID_RE.test(sid) || typeof at !== "number" || !Number.isFinite(at)) continue;
    out.set(sid, { at, turn: isTurnId(turn) ? turn : null });
  }
  return out;
}

/** The marks as stored now, oldest first. The same map until the stored text changes. */
function load(): ReadonlyMap<string, LookedMark> {
  let now: string | null = null;
  try {
    now = window.localStorage.getItem(LOOKED_KEY);
  } catch {
    // No storage: nothing is remembered.
  }
  if (now !== raw) {
    raw = now;
    marks = parse(now);
  }
  return marks;
}

export function readMark(sid: string): LookedMark | null {
  return load().get(sid) ?? null;
}

export function writeMark(sid: string, mark: LookedMark): void {
  if (!SID_RE.test(sid)) return;
  const next = new Map(load());
  // The one just looked at goes to the end: the front is the oldest.
  next.delete(sid);
  next.set(sid, mark);
  const kept = [...next].slice(-MAX_LOOKED).map(([id, m]) => [id, m.at, m.turn]);
  try {
    window.localStorage.setItem(LOOKED_KEY, JSON.stringify(kept));
  } catch {
    return;
  }
  notify();
}

function subscribe(fn: () => void): () => void {
  listeners.add(fn);
  const onStorage = (e: StorageEvent): void => {
    if (e.key === null || e.key === LOOKED_KEY) fn();
  };
  window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(fn);
    window.removeEventListener("storage", onStorage);
  };
}

/** The session's mark; null for a session that was never looked at, or none. */
export function useLookedMark(sid: string | null | undefined): LookedMark | null {
  return useSyncExternalStore(
    subscribe,
    () => (sid ? readMark(sid) : null),
    () => null,
  );
}

// ----------------------------------------------------------------- the visits

const visits = new Map<string, Visit>();

/** The session's visit now, or its last one; null while its terminal is on no page. */
export function useVisit(sid: string | undefined): Visit | null {
  return useSyncExternalStore(
    subscribe,
    () => (sid ? (visits.get(sid) ?? null) : null),
    () => null,
  );
}

/** What an open Conversation view shows of its terminal's session. */
export interface ReaderState {
  readonly atEnd: boolean;
  /** Its newest turn; null when that turn has no id of its own yet. */
  readonly turn: string | null;
}

const readers = new Map<string, ReaderState>();
const looks = new Set<() => void>();

/** The Conversation view of terminal `termId` says what it shows; null once it shows nothing. */
export function reportReader(termId: string, state: ReaderState | null): void {
  if (state === null) readers.delete(termId);
  else readers.set(termId, state);
  for (const look of [...looks]) look();
}

/** Follow terminal `termId`, which is on the page, for session `sid`. Returns what ends that. */
export function watchLooking(termId: string, sid: string, screenAtEnd: () => boolean): () => void {
  let front = false;
  let looking = false;
  let turn: string | null = null;
  const look = (gone = false): void => {
    const now = !gone && document.visibilityState === "visible" && document.hasFocus() && !paneCovered(termId);
    const reader = readers.get(termId);
    const sees = now && (reader ? reader.atEnd : screenAtEnd());
    if (looking && !sees) writeMark(sid, { at: Date.now(), turn });
    if (now && !front) {
      visits.set(sid, { from: readMark(sid), start: Date.now() });
      notify();
    }
    front = now;
    looking = sees;
    if (sees) turn = reader?.turn ?? null;
  };
  const again = (): void => look();
  const leave = (): void => look(true);
  look();
  looks.add(again);
  const uncover = onCover(again);
  for (const e of ["focus", "blur", "pageshow"]) window.addEventListener(e, again);
  window.addEventListener("pagehide", leave);
  for (const e of ["visibilitychange", "fullscreenchange"]) document.addEventListener(e, again);
  return () => {
    leave();
    visits.delete(sid);
    notify();
    looks.delete(again);
    uncover();
    for (const e of ["focus", "blur", "pageshow"]) window.removeEventListener(e, again);
    window.removeEventListener("pagehide", leave);
    for (const e of ["visibilitychange", "fullscreenchange"]) document.removeEventListener(e, again);
  };
}

/**
 * The panel's side. `sid`: the session bound to the terminal, absent while there is none or it is a guess.
 * `screenAtEnd`: the terminal's screen shows and stands at its last line.
 */
export function useLooking(termId: string, sid: string | undefined, screenAtEnd: boolean): void {
  const atEnd = useRef(screenAtEnd);
  atEnd.current = screenAtEnd;
  useEffect(() => (sid ? watchLooking(termId, sid, () => atEnd.current) : undefined), [termId, sid]);
  useEffect(() => {
    for (const look of [...looks]) look();
  }, [screenAtEnd]);
}

// ----------------------------------------------------------------- what is new

export interface Since {
  /** The first new turn; null while it is not loaded, so where the line goes is not known. */
  readonly id: string | null;
  /** The new turns that are loaded. */
  readonly count: number;
  /** There may be more above what is loaded. */
  readonly more: boolean;
}

const timeOf = (t: { readonly ts: string | null }): number => (t.ts === null ? Number.NaN : Date.parse(t.ts));

/**
 * What came between the visit's mark and its start, in `turns` (oldest first). Null on a first visit and when
 * nothing came. What comes during the visit is not new since the last look: the operator is here. `older`: turns
 * before the first one are not loaded.
 */
export function newSince(turns: readonly { readonly id: string; readonly ts: string | null }[], visit: Visit | null, older: boolean): Since | null {
  if (visit === null || visit.from === null) return null;
  const { at, turn } = visit.from;
  const seen = turn === null ? -1 : turns.findIndex((t) => t.id === turn);
  const first = seen >= 0 ? seen + 1 : turns.findIndex((t) => timeOf(t) > at);
  if (first < 0) return null;
  let count = 0;
  // A turn without a time counts by its place.
  while (first + count < turns.length && !(timeOf(turns[first + count]) > visit.start)) count += 1;
  if (count === 0) return null;
  const more = seen < 0 && first === 0 && older;
  return { id: more ? null : turns[first].id, count, more };
}

/** What a list counts: the Conversation view every turn, the Conversation tab the operator's prompts. */
export type Counted = "turn" | "prompt";
const counted = (count: number, what: Counted, more = false): string => `${what}${count === 1 && !more ? "" : "s"}`;

/** The line before the first new one. */
export const sinceText = (count: number, what: Counted): string => `New since you looked: ${count} ${counted(count, what)}`;
/** The control that goes there: its few words, and all of them. */
export const newText = (s: Since): string => `${s.count}${s.more ? "+" : ""} new`;
export const goToNewText = (s: Since, what: Counted): string => `${newText(s)} ${counted(s.count, what, s.more)} since you looked. Go to the first`;

/** Test seam: forget the visits and what is held of the storage. */
export function __resetLooked(): void {
  visits.clear();
  readers.clear();
  raw = null;
  marks = new Map();
  notify();
}
