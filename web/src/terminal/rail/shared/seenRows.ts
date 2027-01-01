// What he has seen of a list in the panel, and which list he left open, for each terminal.
//
// A list is SEEN when its rows have been on the page while the page could be looked at. What is kept is the time of
// the newest row then, in this browser (`kb-term-rail-lists`): a moment, never a name. A row is new when it is
// younger. A terminal without a moment counts from the first time this browser ran a version that keeps them, so
// nothing from before is new. Without storage nothing is remembered and nothing is new.
//
//   * The number on the switch goes when the list has been on the page. The dots stay until he leaves the tab.
//   * While he looks at a list its rows stand still. What arrives waits behind one line ("2 new. Show"); a row that
//     changes changes in its place; one that is gone stays until he comes back.

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

const KEY = "kb-term-rail-lists";
const MAX = 300;

interface Stored {
  /** When this browser first ran a version that keeps this. */
  since: number;
  /** `<topic> <terminal>` to the time of the newest row seen. The one written last stands last. */
  seen: Record<string, number>;
  /** `<tab> <terminal>` to the list that was open. */
  open: Record<string, string>;
}

const listeners = new Set<() => void>();
let raw: string | null = null;
let kept: Stored | null = null;

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

function parse(text: string | null): Stored | null {
  try {
    const v: unknown = JSON.parse(text ?? "null");
    if (!isRecord(v) || typeof v.since !== "number") return null;
    const only = <V>(part: unknown, type: "number" | "string"): Record<string, V> =>
      Object.fromEntries(Object.entries(isRecord(part) ? part : {}).filter(([, x]) => typeof x === type)) as Record<string, V>;
    return { since: v.since, seen: only<number>(v.seen, "number"), open: only<string>(v.open, "string") };
  } catch {
    return null;
  }
}

/** What is stored now; null without storage. The first call of a browser writes its beginning. */
function load(): Stored | null {
  try {
    const now = window.localStorage.getItem(KEY);
    if (kept === null || now !== raw) {
      raw = now;
      kept = parse(now);
      if (kept === null) {
        kept = { since: Date.now(), seen: {}, open: {} };
        raw = JSON.stringify(kept);
        window.localStorage.setItem(KEY, raw);
      }
    }
    return kept;
  } catch {
    return null;
  }
}

function change(part: "seen" | "open", key: string, value: number | string): void {
  const now = load();
  if (now === null || now[part][key] === value) return;
  const { [key]: _was, ...rest } = now[part] as Record<string, number | string>;
  const next = { ...now, [part]: Object.fromEntries([...Object.entries(rest).slice(1 - MAX), [key, value]]) };
  try {
    window.localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Full or refused: it is not remembered.
    return;
  }
  for (const l of [...listeners]) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  const other = (e: StorageEvent): void => {
    if (e.key === KEY || e.key === null) l();
  };
  window.addEventListener("storage", other);
  return () => {
    listeners.delete(l);
    window.removeEventListener("storage", other);
  };
}

// A terminal id holds no space.
const keyOf = (topic: string, termId: string): string => `${topic} ${termId}`;

/** The time of the newest row he has seen of `topic` in this terminal. Infinity without storage: nothing is new. */
export function seenAt(topic: string, termId: string): number {
  const now = load();
  return now === null ? Infinity : (now.seen[keyOf(topic, termId)] ?? now.since);
}

/** `seenAt`, live. */
export function useSeenAt(topic: string, termId: string): number {
  return useSyncExternalStore(subscribe, () => seenAt(topic, termId));
}

/** Rows up to `at` were seen. A mark never goes back. */
export function markSeen(topic: string, termId: string, at: number): void {
  if (at > seenAt(topic, termId)) change("seen", keyOf(topic, termId), at);
}

/** The list that was open in `tab` of this terminal; null the first time. */
export function listLeft(tab: string, termId: string): string | null {
  return load()?.open[keyOf(tab, termId)] ?? null;
}

export function rememberList(tab: string, termId: string, list: string): void {
  change("open", keyOf(tab, termId), list);
}

/** A restarted terminal goes on under a new id: it has what `from` had. */
export function moveSeen(from: string, to: string): void {
  const now = load();
  if (now === null) return;
  for (const part of ["seen", "open"] as const) {
    for (const [key, value] of Object.entries(now[part] as Record<string, number | string>)) {
      if (key.endsWith(` ${from}`)) change(part, `${key.slice(0, -from.length)}${to}`, value);
    }
  }
}

/** Whether the page can be looked at. */
function usePageShown(): boolean {
  return useSyncExternalStore(
    (l) => {
      document.addEventListener("visibilitychange", l);
      return () => document.removeEventListener("visibilitychange", l);
    },
    () => document.visibilityState !== "hidden",
  );
}

export interface NewRows<T> {
  /** The rows to draw, in the order they had when the list came to the page. */
  rows: readonly T[];
  /** Has a dot: it was not seen before this visit of the tab. */
  isNew: (row: T) => boolean;
  /** The number on the switch. */
  fresh: number;
  /** How many wait behind the line. */
  waiting: number;
  /** Put them in. */
  show: () => void;
  /** He can see all there is now: the list is on the page, the page can be looked at, and nothing waits. */
  looked: boolean;
}

/**
 * The rows of one list of a tab. Call it where the tab lives, not in the list: the dots stay while the other list
 * is open. The caller gives the component a new `key` for another terminal.
 *
 * `key` and `atOf` are functions of the module, not made anew at each render. `rows` is undefined until ALL its reads have answered or failed: half a list would be taken for the whole one.
 */
export function useNewRows<T>({ topic, termId, rows, keyOf: key, atOf, shown }: { topic: string; termId: string; rows: readonly T[] | undefined; keyOf: (row: T) => string; atOf: (row: T) => number; shown: boolean }): NewRows<T> {
  const [before] = useState(() => seenAt(topic, termId));
  const seen = useSeenAt(topic, termId);
  const visible = usePageShown();
  const [held, setHeld] = useState<readonly string[] | null>(null);
  /** What a held row was when it was there last. */
  const last = useRef(new Map<string, T>());

  const filled = rows !== undefined && rows.length > 0;
  useEffect(() => {
    if (!shown) setHeld(null);
    else if (filled) setHeld((now) => now ?? rows.map(key));
    // Only the moment it comes to the page, or gets its first rows: later ones wait.
  }, [shown, filled]);

  const now = useMemo(() => new Map((rows ?? []).map((r) => [key(r), r])), [rows, key]);
  const order = shown ? held : null;
  const drawn = useMemo(
    () =>
      order === null
        ? (rows ?? [])
        : order.flatMap((k) => {
            const row = now.get(k) ?? last.current.get(k);
            return row === undefined ? [] : [row];
          }),
    [order, rows, now],
  );
  useEffect(() => {
    last.current = new Map(drawn.map((r) => [key(r), r]));
  }, [drawn, key]);

  const waiting = order === null ? 0 : [...now.keys()].filter((k) => !order.includes(k)).length;
  const looked = shown && visible && waiting === 0;
  const newest = looked && held !== null ? drawn.reduce((at, r) => Math.max(at, atOf(r)), 0) : 0;
  useEffect(() => {
    if (newest > 0) markSeen(topic, termId, newest);
  }, [newest, topic, termId]);

  const show = useCallback(() => setHeld((rows ?? []).map(key)), [rows, key]);
  const isNew = useCallback((row: T) => atOf(row) > before, [atOf, before]);
  return {
    rows: drawn,
    isNew,
    fresh: order !== null ? waiting : (rows ?? []).filter((r) => atOf(r) > seen).length,
    waiting,
    show,
    looked,
  };
}
