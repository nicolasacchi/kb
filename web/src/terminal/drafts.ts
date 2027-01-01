// The text typed in the right panel and not sent yet, by terminal and field. The panel's content leaves the page
// when the panel shrinks, closes or shows another tab or another terminal; what was typed waits here.
//
//   * Text the person typed (STORED_FIELDS) is also kept in this browser's storage, one key for each field, so it is
//     still there after the browser or the machine was closed. It is dropped after DRAFTS_KEEP_MS, when it is sent
//     or emptied, and with its terminal. It is never sent anywhere or logged. Which folder or filter was open is not
//     stored.
//   * A draft belongs to one terminal and is never read for another.
//   * An empty text is no draft: sending, cancelling and emptying a field all end it.
//   * That a text is on its way outlives its field on the page too: one that comes back before the answer
//     cannot be sent twice.
//   * Bounded: past DRAFTS_MAX fields or DRAFTS_MAX_CHARS characters the ones typed in longest ago go. The one
//     typed in last always stays.
//   * A terminal that left the list takes its drafts with it, once none of its fields is on the page. A text read
//     back from storage is kept until this page has seen its terminal in the list: another kb, or a list that is
//     not whole yet, must not erase it.

import { useCallback, useLayoutEffect, useMemo, useSyncExternalStore } from "react";

export const DRAFTS_MAX = 100;
export const DRAFTS_MAX_CHARS = 2_000_000;
export const DRAFTS_KEEP_MS = 14 * 24 * 60 * 60 * 1000;
export const DRAFTS_STORE = "kb-term-draft:";

/** The fields that hold words of the person which are not sent yet: what "typed, not sent" counts. */
const TEXT_FIELDS = /^(queue-new|queue-edit|remember|remember-summary|file-text|file-name|note .+|flag .+|right .+|fix .+|board-answer .+|board-note .+)$/s;
/** Those, and the two that say which entry such a text belongs to. */
const STORED_FIELDS = /^(queue-new|queue-edit|queue-edit-id|remember|remember-summary|file-text|file-name|board-ask|note .+|flag .+|right .+|fix .+|board-answer .+|board-note .+)$/s;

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
/** Read back from storage, and their terminal not yet seen in the list. */
const restored = new Set<string>();
/** The browser refused to store these: they live as long as the page. */
const refused = new Set<string>();

const fieldOf = (key: string): string => key.slice(key.indexOf(" ") + 1);

/** A browser that refuses storage (private mode, full) keeps the text for this page load, and nothing breaks. */
function store(key: string, text: string | null): void {
  if (!STORED_FIELDS.test(fieldOf(key))) return;
  refused.delete(key);
  try {
    if (text === null) window.localStorage.removeItem(DRAFTS_STORE + key);
    else window.localStorage.setItem(DRAFTS_STORE + key, JSON.stringify({ text, at: Date.now() }));
  } catch {
    if (text !== null) refused.add(key);
    try {
      // An older text must not come back in the place of the one that could not be written.
      window.localStorage.removeItem(DRAFTS_STORE + key);
    } catch {
      // No storage at all.
    }
  }
}

/** A stored value that is whole and young enough, or null. */
function readStored(raw: string | null, now: number): { text: string; at: number } | null {
  if (raw === null) return null;
  try {
    const v = JSON.parse(raw) as { text?: unknown; at?: unknown };
    if (typeof v.text !== "string" || v.text === "" || typeof v.at !== "number") return null;
    return now - v.at > DRAFTS_KEEP_MS ? null : { text: v.text, at: v.at };
  } catch {
    return null;
  }
}

function storedKeys(): string[] {
  try {
    const out: string[] = [];
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const k = window.localStorage.key(i);
      if (k !== null && k.startsWith(DRAFTS_STORE)) out.push(k);
    }
    return out;
  } catch {
    return [];
  }
}

/** Read the stored texts, oldest first; what is too old or unreadable is removed. */
function restore(now: number = Date.now()): void {
  if (typeof window === "undefined") return;
  const found: { key: string; text: string; at: number }[] = [];
  for (const k of storedKeys()) {
    const v = readStored(window.localStorage.getItem(k), now);
    if (v === null) window.localStorage.removeItem(k);
    else found.push({ key: k.slice(DRAFTS_STORE.length), ...v });
  }
  found.sort((a, b) => a.at - b.at);
  for (const { key, text } of found) {
    drafts.set(key, { termId: key.slice(0, key.indexOf(" ")), text });
    restored.add(key);
    chars += text.length;
  }
  trim(null);
}

/** The id a terminal has now. */
function idNow(termId: string): string {
  let id = termId;
  for (let next = movedTo.get(id); next !== undefined; next = movedTo.get(id)) id = next;
  return id;
}

// A terminal id holds no space.
const keyOf = (termId: string, field: string): string => `${idNow(termId)} ${field}`;

/** Out of this page's memory only. */
function forget(key: string): void {
  chars -= drafts.get(key)?.text.length ?? 0;
  drafts.delete(key);
  restored.delete(key);
}

function drop(key: string): void {
  forget(key);
  store(key, null);
}

/** Past a bound the ones typed in longest ago go; `keep` stays. */
function trim(keep: string | null): void {
  for (const old of drafts.keys()) {
    if (old === keep || (drafts.size <= DRAFTS_MAX && chars <= DRAFTS_MAX_CHARS)) break;
    drop(old);
  }
}

function tell(): void {
  for (const reader of [...readers]) reader();
}

function write(termId: string, field: string, text: string): void {
  const key = keyOf(termId, field);
  if ((drafts.get(key)?.text ?? "") === text) return;
  if (text === "") drop(key);
  else {
    forget(key);
    drafts.set(key, { termId: idNow(termId), text });
    chars += text.length;
    store(key, text);
    trim(key);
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

/** What is unsent in `field` now, for a tab that opens where he was writing. */
export const draftNow = (termId: string, field: string): string => drafts.get(keyOf(termId, field))?.text ?? "";

/** Whether `field` of `termId` is being sent, and the switch for it, which keeps to that terminal as the draft's setter does. */
export function useSending(termId: string, field: string): [on: boolean, set: (on: boolean) => void] {
  const on = useSyncExternalStore(subscribe, () => sending.has(keyOf(termId, field)));
  const set = useCallback((next: boolean): void => setSending(termId, field, next), [termId, field]);
  return [on, set];
}

/** The unsent text of one field is another field's now (what it answers got a new number). A text that is there already stays. */
export function moveDraft(termId: string, from: string, to: string): void {
  const text = drafts.get(keyOf(termId, from))?.text;
  if (text === undefined || drafts.has(keyOf(termId, to))) return;
  write(termId, to, text);
  write(termId, from, "");
}

/** The unsent text of a field, for one that is not on the page. */
export function draftOf(termId: string, field: string): string {
  return drafts.get(keyOf(termId, field))?.text ?? "";
}

/** What was sent is no draft any more. A text that changed while it was on its way stays. */
export function endDraft(termId: string, field: string, sent: (text: string) => boolean): void {
  if (sent(draftOf(termId, field))) write(termId, field, "");
}

/** `useSending`'s switch, for a sender that outlives the field. */
export function setSending(termId: string, field: string, on: boolean): void {
  if (on) sending.add(keyOf(termId, field));
  else sending.delete(keyOf(termId, field));
  tell();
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
  for (const [key, { termId }] of drafts) {
    if (present.has(termId)) restored.delete(key);
    else if (!shown.has(termId) && !restored.has(key)) drop(key);
  }
}

/** Drop every draft (the terminals may not be read any more). */
export function clearDrafts(): void {
  for (const k of storedKeys()) window.localStorage.removeItem(k);
  drafts.clear();
  restored.clear();
  refused.clear();
  sending.clear();
  movedTo.clear();
  chars = 0;
  tell();
}

/** The terminals that have typed, unsent words in kb, as one string (ids are without spaces); `!` before one: not stored. */
function textTerms(): string {
  const ids = new Map<string, boolean>();
  for (const [key, { termId }] of drafts) {
    if (TEXT_FIELDS.test(fieldOf(key))) ids.set(termId, (ids.get(termId) ?? true) && !refused.has(key));
  }
  return [...ids].map(([id, isStored]) => `${isStored ? "" : "!"}${id}`).sort().join(" ");
}

/** The terminals with typed, unsent words in the panel's fields, and whether this browser keeps all of them. */
export function useDraftTerms(): ReadonlyMap<string, boolean> {
  const joined = useSyncExternalStore(subscribe, textTerms);
  return useMemo(() => new Map(joined === "" ? [] : joined.split(" ").map((x) => [x.replace("!", ""), !x.startsWith("!")])), [joined]);
}

/** What a page load does: forget this page's memory and read the storage again. */
export function reloadDrafts(): void {
  drafts.clear();
  restored.clear();
  refused.clear();
  chars = 0;
  restore();
  tell();
}

restore();

// Another tab of this browser typed or sent: this one says the same.
if (typeof window !== "undefined") {
  window.addEventListener("storage", (e) => {
    if (e.key === null || !e.key.startsWith(DRAFTS_STORE)) return;
    const key = e.key.slice(DRAFTS_STORE.length);
    const v = readStored(e.newValue, Date.now());
    forget(key);
    if (v !== null) {
      drafts.set(key, { termId: key.slice(0, key.indexOf(" ")), text: v.text });
      restored.add(key);
      chars += v.text.length;
    }
    tell();
  });
}
