// The question that was sent to several terminals last, kept in this browser: its answers are found by it
// (`compareModel.ts`), also after a reload. One question at a time, and no answer. It is forgotten with its
// terminals: once fewer than two of them are listed, there is nothing left to compare.

import { useSyncExternalStore } from "react";
import { openTermParam } from "../../lib/termId";

export const LAST_QUESTION_KEY = "kb.term.compare";
/** So many answers next to each other can still be read. */
export const MAX_COLUMNS = 6;

export interface LastQuestion {
  /** As it was sent: trimmed. */
  readonly text: string;
  /** When it was sent (epoch ms, this browser's clock). */
  readonly at: number;
  /** The terminals that took it, or may have. */
  readonly asked: readonly string[];
  /** The terminals whose answers stand next to each other. */
  readonly columns: readonly string[];
}

const idsOf = (v: unknown): string[] => (Array.isArray(v) ? v.filter((id): id is string => typeof id === "string" && openTermParam(id) !== null) : []);

function parse(stored: string | null): LastQuestion | null {
  try {
    const v = JSON.parse(stored ?? "null") as Partial<Record<keyof LastQuestion, unknown>> | null;
    if (typeof v !== "object" || v === null || typeof v.text !== "string" || v.text === "" || typeof v.at !== "number" || !Number.isFinite(v.at)) return null;
    const columns = idsOf(v.columns).slice(0, MAX_COLUMNS);
    return columns.length < 2 ? null : { text: v.text, at: v.at, asked: idsOf(v.asked), columns };
  } catch {
    return null;
  }
}

let raw: string | null = null;
let held: LastQuestion | null = null;
/** The storage did not take the question: this page load alone has it. */
let memory: LastQuestion | null = null;
const readers = new Set<() => void>();

/** The same object until the question changes. */
export function lastQuestion(): LastQuestion | null {
  if (memory !== null) return memory;
  let now: string | null = null;
  try {
    now = window.localStorage.getItem(LAST_QUESTION_KEY);
  } catch {
    // No storage, no question from an earlier page.
  }
  if (now !== raw) {
    raw = now;
    held = parse(now);
  }
  return held;
}

function tell(): void {
  for (const reader of [...readers]) reader();
}

function save(q: LastQuestion | null): void {
  memory = null;
  try {
    if (q === null) window.localStorage.removeItem(LAST_QUESTION_KEY);
    else window.localStorage.setItem(LAST_QUESTION_KEY, JSON.stringify(q));
  } catch {
    memory = q;
  }
  tell();
}

/** A question was sent. One that nobody took, or that has no two columns, leaves the one before it. */
export function noteQuestion(q: LastQuestion): void {
  const columns = q.columns.slice(0, MAX_COLUMNS);
  if (q.asked.length > 0 && columns.length >= 2) save({ ...q, columns });
}

/** Leave out the terminals that are not in `listed`, a list that was read well. */
export function forgetQuestion(listed: readonly string[]): void {
  const q = lastQuestion();
  if (q === null) return;
  const columns = q.columns.filter((id) => listed.includes(id));
  if (columns.length < 2) save(null);
  else if (columns.length < q.columns.length) save({ ...q, columns });
}

function onStorage(e: StorageEvent): void {
  if (e.key === null || e.key === LAST_QUESTION_KEY) tell();
}

function subscribe(reader: () => void): () => void {
  if (readers.size === 0) window.addEventListener("storage", onStorage);
  readers.add(reader);
  return () => {
    readers.delete(reader);
    if (readers.size === 0) window.removeEventListener("storage", onStorage);
  };
}

export function useLastQuestion(): LastQuestion | null {
  return useSyncExternalStore(subscribe, lastQuestion, () => null);
}
