// When the operator last LOOKED at a session, and what is new since then.
//
// Looked at: the page is visible, its window has the keyboard, the terminal's pane is not under another one's
// full screen, somebody is there, and what shows stands at its end: the conversation's newest turn while the
// Conversation view is open, else the terminal's last line. The moment and the newest turn the conversation showed
// then are the session's MARK. When a look counts, and when a visit begins and ends, is `visit.ts`.
//
// A visit keeps the mark it began with, so the line "New since you looked" stays where it is while the mark moves on.
//
// Marks are kept in this browser (`kb-term-looked`), per session, the most recent MAX_LOOKED of them: a moment and
// a turn's id, never text. `lookedSync.ts` keeps them the same on every device: what is written here and is not with
// the daemon yet is in `kb-term-looked-unsent`. Without storage nothing is remembered and nothing is new. A terminal
// bound only by its folder has no mark: its session is a guess.

import { useEffect, useRef, useSyncExternalStore } from "react";
import { onCover } from "./coverPage";
import { isTurnId } from "./rail/convBookmarks";
import { paneCovered } from "./split/splitPage";
import { BACK_MS, IDLE_MS, NOBODY, step, type LookedMark, type Presence, type Visit } from "./visit";

export const LOOKED_KEY = "kb-term-looked";
/** The sessions whose mark the daemon does not have yet; absent while this browser never spoke to one that keeps them. */
export const UNSENT_KEY = "kb-term-looked-unsent";
export const MAX_LOOKED = 200;
// The grammar of the snooze store's session ids (lib/snooze.ts).
const SID_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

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
  put(sid, mark);
  tell?.();
}

function put(sid: string, mark: LookedMark | null): void {
  // First that it is unsent, then the mark: another tab never takes it for one the daemon knows.
  setUnsent((ids) => (mark === null ? ids.delete(sid) : ids.add(sid)));
  const next = new Map(load());
  // The one just looked at goes to the end: the front is the oldest.
  next.delete(sid);
  if (mark !== null) next.set(sid, mark);
  store(next);
}

/** The session's mark is again what it was; null: it had none. */
export function restoreMark(sid: string, was: LookedMark | null): void {
  const now = readMark(sid);
  if (now === null && was === null) return;
  put(sid, was);
  if (now !== null) undone.push({ sid, at: now.at, was });
  tell?.();
}

// -------------------------------------------------------- the daemon's marks

export interface Undone {
  readonly sid: string;
  /** The mark that was taken back. */
  readonly at: number;
  readonly was: LookedMark | null;
}

/** Marks that were taken back and that the daemon may have. In memory: they are sent within moments. */
let undone: Undone[] = [];
/** Told of every mark that is written or taken back here (`lookedSync.ts`). */
let tell: (() => void) | null = null;
export function onMarkWritten(fn: (() => void) | null): void {
  tell = fn;
}

/** Null: this browser never told the daemon, so it has none of the marks. */
function readUnsent(): Set<string> | null {
  try {
    const v: unknown = JSON.parse(window.localStorage.getItem(UNSENT_KEY) ?? "null");
    return Array.isArray(v) ? new Set(v.filter((s): s is string => typeof s === "string")) : null;
  } catch {
    return null;
  }
}
function setUnsent(change: (ids: Set<string>) => void): void {
  const ids = readUnsent();
  // While all of them are unsent there is nothing to note.
  if (ids === null) return;
  change(ids);
  storeUnsent(ids);
}
function storeUnsent(ids: ReadonlySet<string>): void {
  try {
    window.localStorage.setItem(UNSENT_KEY, JSON.stringify([...ids].slice(-MAX_LOOKED)));
  } catch {
    // No storage: there are no marks either.
  }
}

export interface Outbox {
  readonly marks: readonly (readonly [string, LookedMark])[];
  readonly undone: readonly Undone[];
}
/** What the daemon has to hear: the marks it does not have, newest last, and those taken back. */
export function outbox(): Outbox {
  const unsent = readUnsent();
  return { marks: [...load()].filter(([sid]) => unsent === null || unsent.has(sid)), undone: [...undone] };
}

/**
 * The daemon's marks are the marks, except those it does not have yet: of these the later one counts. `sent` is what
 * it had been told before it answered; a mark that changed since then is still unsent.
 */
export function adoptMarks(theirs: ReadonlyMap<string, LookedMark>, sent?: Outbox): void {
  const told = new Map(sent?.marks);
  undone = undone.filter((u) => !sent?.undone.includes(u));
  const mine = load();
  const unsent = readUnsent() ?? new Set(mine.keys());
  for (const sid of [...unsent]) {
    const mark = mine.get(sid);
    const known = theirs.get(sid);
    if (mark === undefined || told.get(sid)?.at === mark.at || (known !== undefined && known.at >= mark.at)) unsent.delete(sid);
  }
  const next = new Map(theirs);
  for (const sid of unsent) next.set(sid, mine.get(sid)!);
  // Taken back here and not told yet: not from there again.
  for (const u of undone) {
    if (next.get(u.sid)?.at !== u.at) continue;
    if (u.was === null) next.delete(u.sid);
    else next.set(u.sid, u.was);
  }
  storeUnsent(unsent);
  const sorted = new Map([...next].sort(([, a], [, b]) => a.at - b.at));
  if (!sameMarks(sorted, mine)) store(sorted);
}

function sameMarks(a: ReadonlyMap<string, LookedMark>, b: ReadonlyMap<string, LookedMark>): boolean {
  if (a.size !== b.size) return false;
  for (const [sid, m] of a) {
    const o = b.get(sid);
    if (o === undefined || o.at !== m.at || o.turn !== m.turn) return false;
  }
  return true;
}

let wanted = false;
/** Something on the page reads marks, or did: only then are the daemon's asked for. */
export function useMarksWanted(): boolean {
  return useSyncExternalStore(
    (fn) => {
      wanting.add(fn);
      return () => {
        wanting.delete(fn);
      };
    },
    () => wanted,
    () => false,
  );
}
const wanting = new Set<() => void>();

function store(next: ReadonlyMap<string, LookedMark>): void {
  const kept = [...next].slice(-MAX_LOOKED).map(([id, m]) => [id, m.at, m.turn]);
  try {
    window.localStorage.setItem(LOOKED_KEY, JSON.stringify(kept));
  } catch {
    return;
  }
  notify();
}

function onStorage(e: StorageEvent): void {
  if (e.key === null || e.key === LOOKED_KEY) notify();
}
/** One storage listener for all who listen. */
function subscribe(fn: () => void): () => void {
  if (listeners.size === 0) window.addEventListener("storage", onStorage);
  listeners.add(fn);
  if (!wanted) {
    wanted = true;
    // Not in the middle of the reader's own render or effect.
    queueMicrotask(() => wanting.forEach((w) => w()));
  }
  return () => {
    listeners.delete(fn);
    if (listeners.size === 0) window.removeEventListener("storage", onStorage);
  };
}

/** Every mark, for a list of sessions. The same map until one changes. */
export function useLookedMarks(): ReadonlyMap<string, LookedMark> {
  return useSyncExternalStore(subscribe, load, load);
}

/** When the session was last looked at (epoch milliseconds); null for one that never was, or none. */
export function useLookedAt(sid: string | null | undefined): number | null {
  return useSyncExternalStore(
    subscribe,
    () => (sid ? (readMark(sid)?.at ?? null) : null),
    () => null,
  );
}

// ----------------------------------------------------------------- the visits

/** By session: of the terminals on the page, and of those that left it less than BACK_MS ago. */
const presences = new Map<string, Presence>();

/** The session's visit now, or the last one while its terminal is on the page or has only just left it. */
export function useVisit(sid: string | undefined): Visit | null {
  return useSyncExternalStore(
    subscribe,
    () => (sid ? (presences.get(sid)?.visit ?? null) : null),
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
  lookAgain();
}

function lookAgain(): void {
  for (const look of [...looks]) look();
}

/** The operator's last key, pointer or wheel, or their coming to the page. */
let lastInput = 0;
let listening = false;

function onInput(): void {
  const now = Date.now();
  const back = now - lastInput >= IDLE_MS;
  // Nobody was there until now: that ends first, also when no timer could say so (the machine slept).
  if (back) lookAgain();
  lastInput = now;
  if (back) lookAgain();
}

/** From the first terminal on, for as long as the page lives: a terminal that is shown again is not an input. */
function listenForInput(): void {
  if (listening) return;
  listening = true;
  lastInput = Date.now();
  // Captured: the terminal and the lists stop some of these on their way up.
  for (const e of ["keydown", "pointerdown", "pointermove", "wheel"]) window.addEventListener(e, onInput, { capture: true, passive: true });
  for (const e of ["focus", "pageshow"]) window.addEventListener(e, onInput);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") onInput();
  });
}

/** Follow terminal `termId`, which is on the page, for session `sid`. Returns what ends that. */
export function watchLooking(termId: string, sid: string, screenAtEnd: () => boolean): () => void {
  listenForInput();
  let timer: number | undefined;
  const look = (gone = false): void => {
    const now = Date.now();
    const reader = readers.get(termId);
    const was = presences.get(sid) ?? NOBODY;
    const { presence, mark, wake } = step(
      was,
      now,
      {
        shown: !gone && document.visibilityState === "visible" && document.hasFocus() && !paneCovered(termId),
        atEnd: reader ? reader.atEnd : screenAtEnd(),
        turn: reader?.turn ?? null,
        input: lastInput,
      },
      () => readMark(sid),
    );
    presences.set(sid, presence);
    window.clearTimeout(timer);
    timer = wake === null ? undefined : window.setTimeout(again, wake - now);
    if (mark !== null) writeMark(sid, mark);
    if (presence.visit !== was.visit) notify();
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
    looks.delete(again);
    leave();
    // The visit goes on if the terminal is back soon; after that it is forgotten.
    const left = presences.get(sid);
    window.setTimeout(() => {
      if (presences.get(sid) !== left) return;
      presences.delete(sid);
      notify();
    }, BACK_MS);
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
  useEffect(lookAgain, [screenAtEnd]);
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
 * before the first one are not loaded. While the turn seen last is among those, the first new one may be too: its
 * time cannot tell, a turn can be older than the look and yet not have been shown. The prompts are not all turns, so
 * there a missing one says nothing.
 */
export function newSince(
  turns: readonly { readonly id: string; readonly ts: string | null }[],
  visit: Visit | null,
  older: boolean,
  what: Counted,
): Since | null {
  if (visit === null || visit.from === null) return null;
  const { at, turn } = visit.from;
  const seen = turn === null ? -1 : turns.findIndex((t) => t.id === turn);
  const first = seen >= 0 ? seen + 1 : turns.findIndex((t) => timeOf(t) > at);
  if (first < 0) return null;
  let count = 0;
  // A turn without a time counts by its place.
  while (first + count < turns.length && !(timeOf(turns[first + count]) > visit.start)) count += 1;
  if (count === 0) return null;
  const more = seen < 0 && older && (first === 0 || (turn !== null && what === "turn"));
  return { id: more ? null : turns[first].id, count, more };
}

/** What a list counts: the Conversation view every turn, the Conversation tab the operator's prompts. */
export type Counted = "turn" | "prompt";
const counted = (count: number, what: Counted, more = false): string => `${what}${count === 1 && !more ? "" : "s"}`;

/** The line before the first new one. */
export const sinceText = (count: number, what: Counted): string => `New since you looked: ${count} ${counted(count, what)}`;
/** The same line in a list with its newest on top: the new ones stand above it. */
export const sinceAboveText = (count: number, what: Counted): string => `Above: ${count} new ${counted(count, what)} since you looked`;
/** The control that goes there: its few words, and all of them. */
export const newText = (s: Since): string => `${s.count}${s.more ? "+" : ""} new`;
export const goToNewText = (s: Since, what: Counted, end: "first" | "oldest" = "first"): string =>
  `${newText(s)} ${counted(s.count, what, s.more)} since you looked. Go to the ${end}`;

/** Test seam: forget the visits and what is held of the storage; the operator has just come. */
export function __resetLooked(): void {
  presences.clear();
  lastInput = Date.now();
  readers.clear();
  raw = null;
  marks = new Map();
  undone = [];
  notify();
}
