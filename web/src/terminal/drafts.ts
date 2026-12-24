// The text typed in the right panel and not sent yet, by terminal and field. The panel's content leaves the page
// when the panel shrinks, closes or shows another tab or another terminal; what was typed waits here.
//
//   * For this page load only: nothing is stored, sent or logged.
//   * A draft belongs to one terminal and is never read for another.
//   * An empty text is no draft: sending, cancelling and emptying a field all end it.
//   * That a text is on its way outlives its field on the page too: one that comes back before the answer
//     cannot be sent twice.
//   * Bounded: past DRAFTS_MAX fields or DRAFTS_MAX_CHARS characters the ones typed in longest ago go. The one
//     typed in last always stays.
//   * A terminal that left the list takes its drafts with it, once none of its fields is on the page.

import { useCallback, useLayoutEffect, useSyncExternalStore } from "react";

export const DRAFTS_MAX = 100;
export const DRAFTS_MAX_CHARS = 2_000_000;

interface Kept {
  termId: string;
  text: string;
}

/** Oldest change first. */
const drafts = new Map<string, Kept>();
/** How many fields of a terminal are on the page. */
const shown = new Map<string, number>();
const readers = new Set<() => void>();
/** The fields whose text is on its way, by the same keys as the drafts. */
const sending = new Set<string>();
/** A restarted terminal's old id to its new one: an answer to what was sent under the old one finds its text. */
const movedTo = new Map<string, string>();
let chars = 0;

/** The id a terminal has now. */
function idNow(termId: string): string {
  let id = termId;
  for (let next = movedTo.get(id); next !== undefined; next = movedTo.get(id)) id = next;
  return id;
}

// A terminal id holds no space.
const keyOf = (termId: string, field: string): string => `${idNow(termId)} ${field}`;

function drop(key: string): void {
  chars -= drafts.get(key)?.text.length ?? 0;
  drafts.delete(key);
}

function tell(): void {
  for (const reader of [...readers]) reader();
}

function write(termId: string, field: string, text: string): void {
  const key = keyOf(termId, field);
  if ((drafts.get(key)?.text ?? "") === text) return;
  drop(key);
  if (text !== "") {
    drafts.set(key, { termId: idNow(termId), text });
    chars += text.length;
    for (const old of drafts.keys()) {
      if (old === key || (drafts.size <= DRAFTS_MAX && chars <= DRAFTS_MAX_CHARS)) break;
      drop(old);
    }
  }
  tell();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

export type SetDraft = (next: string | ((now: string) => string)) => void;

/**
 * The unsent text of `field` in the panel of `termId`, "" when there is none, and its setter. Set it to "" when
 * it is sent, cancelled or emptied. The setter keeps to the terminal it was made for, so an answer that arrives
 * after a switch ends the right draft; let that one pass a function and leave a text that changed meanwhile.
 */
export function useDraft(termId: string, field: string): [text: string, set: SetDraft] {
  const text = useSyncExternalStore(subscribe, () => drafts.get(keyOf(termId, field))?.text ?? "");
  useLayoutEffect(() => {
    shown.set(termId, (shown.get(termId) ?? 0) + 1);
    return () => {
      const left = (shown.get(termId) ?? 1) - 1;
      if (left > 0) shown.set(termId, left);
      else shown.delete(termId);
    };
  }, [termId]);
  const set = useCallback<SetDraft>(
    (next) => write(termId, field, typeof next === "string" ? next : next(drafts.get(keyOf(termId, field))?.text ?? "")),
    [termId, field],
  );
  return [text, set];
}

/** Whether `field` of `termId` is being sent, and the switch for it, which keeps to that terminal as the draft's setter does. */
export function useSending(termId: string, field: string): [on: boolean, set: (on: boolean) => void] {
  const on = useSyncExternalStore(subscribe, () => sending.has(keyOf(termId, field)));
  const set = useCallback(
    (next: boolean): void => {
      if (next) sending.add(keyOf(termId, field));
      else sending.delete(keyOf(termId, field));
      tell();
    },
    [termId, field],
  );
  return [on, set];
}

/** A restarted terminal goes on under a new id: the unsent text of `from`, and what is on its way, is `to`'s now. */
export function moveDrafts(from: string, to: string): void {
  const moved = [...drafts].filter(([, kept]) => kept.termId === from);
  const sent = [...sending].filter((key) => key.startsWith(`${from} `));
  for (const [key] of moved) drop(key);
  movedTo.set(from, to);
  for (const [key, { text }] of moved) write(to, key.slice(from.length + 1), text);
  for (const key of sent) {
    sending.delete(key);
    sending.add(keyOf(to, key.slice(from.length + 1)));
  }
  tell();
}

/** Drop the drafts of the terminals that are not in `present`, but for those with a field on the page. */
export function forgetDrafts(present: ReadonlySet<string>): void {
  for (const [key, { termId }] of drafts) if (!present.has(termId) && !shown.has(termId)) drop(key);
}

/** Drop every draft (the terminals may not be read any more). */
export function clearDrafts(): void {
  drafts.clear();
  sending.clear();
  movedTo.clear();
  chars = 0;
  tell();
}
