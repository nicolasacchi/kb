// What the operator did in Review changes and has not sent: the comments, the files he has seen, the message he
// edited, and what he sent last. By terminal, in this browser's localStorage, so a reload or another page loses
// nothing; it goes nowhere until he sends it.
//
//   * Nothing written is thrown away by leaving: text that is being typed is kept with its comment as `draft`.
//   * "Seen" is about a file as it was: the mark holds the file's own signature and is void when that changes.
//   * Another tab's change is taken over, unless this tab has one of its own on the way to storage.
//   * Storage that refuses costs the reload, not the text: `useKept` says so.
//   * A review nobody touched for REVIEW_DAYS goes with the next page load.

import { useSyncExternalStore } from "react";
import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import type { ChangesBase } from "../rail/changes/diffApi";
import type { Anchor } from "./anchor";

/** The copy a comment was written in, as it was then: the agent is told the folder. */
export interface CommentCopy {
  id: string;
  name: string;
  folder: string;
}

export interface ReviewComment {
  id: string;
  /** Absent: the terminal's own folder, as for every comment from before copies could be read. */
  copy?: CommentCopy;
  base: ChangesBase;
  path: string;
  /** Null: about the whole file. */
  at: Anchor | null;
  /** What was saved; "" for one that was never saved. */
  text: string;
  /** What is typed and not saved. */
  draft?: string;
  /** Its lines are not in the file any more as they were. */
  changed?: true;
}

/** `waits`: kept by the daemon until the agent is done. `written`: in the input line, without its Enter. `unknown`: no clear answer. */
export type SentHow = "sent" | "waits" | "written" | "unknown";

export interface SentReview {
  id: string;
  /** Unix seconds. */
  at: number;
  how: SentHow;
  text: string;
  comments: ReviewComment[];
}

export interface Review {
  comments: readonly ReviewComment[];
  /** File key (`seenKey`) to the signature it was seen with. */
  seen: Readonly<Record<string, string>>;
  /** The edited message, and the one it was made from. */
  message?: { of: string; text: string };
  /** Newest first. */
  sent: readonly SentReview[];
}

export const REVIEW_PREFIX = "kb.term.review.";
export const REVIEW_DAYS = 30;
export const SENT_KEPT = 10;
const SEEN_KEPT = 2_000;
/** Quiet time before typed text is written to storage. */
export const TYPING_MS = 300;

const EMPTY: Review = { comments: [], seen: {}, sent: [] };

const reviews = new Map<string, Review>();
const readers = new Set<() => void>();
/** Terminals with a change that is not in storage yet. */
const unsaved = new Set<string>();
let timer: number | null = null;
let kept = true;
let listening = false;

const keyOf = (termId: string): string => `${REVIEW_PREFIX}${termId}`;

function tell(): void {
  for (const reader of [...readers]) reader();
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

function anchorFrom(v: unknown): Anchor | null {
  if (!isObject(v)) return null;
  const { side, from, to, quote } = v;
  if (side !== "new" && side !== "old" && side !== "both") return null;
  if (typeof from !== "number" || typeof to !== "number" || !Array.isArray(quote)) return null;
  return { side, from, to, quote: quote.filter((q) => typeof q === "string") };
}

function copyFrom(v: unknown): CommentCopy | undefined {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.name !== "string" || typeof v.folder !== "string") return undefined;
  return { id: v.id, name: v.name, folder: v.folder };
}

function commentsFrom(v: unknown): ReviewComment[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((c: unknown): ReviewComment[] => {
    if (!isObject(c) || typeof c.id !== "string" || typeof c.path !== "string" || typeof c.text !== "string") return [];
    // A field that was open and empty when the page went.
    if (c.text === "" && (typeof c.draft !== "string" || c.draft.trim() === "")) return [];
    const copy = copyFrom(c.copy);
    // In a copy that cannot be read out it would be sent for a file of another folder.
    if (c.copy !== undefined && copy === undefined) return [];
    return [
      {
        id: c.id,
        ...(copy === undefined ? {} : { copy }),
        base: c.base === "branch" ? "branch" : "head",
        path: c.path,
        at: anchorFrom(c.at),
        text: c.text,
        ...(typeof c.draft === "string" ? { draft: c.draft } : {}),
        ...(c.changed === true ? { changed: true as const } : {}),
      },
    ];
  });
}

const HOWS: readonly SentHow[] = ["sent", "waits", "written", "unknown"];

/** A stored review, each part of it that can be read. */
function decode(raw: string | null): Review {
  if (raw === null) return EMPTY;
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return EMPTY;
  }
  if (!isObject(v)) return EMPTY;
  const m = v.message;
  return {
    comments: commentsFrom(v.comments),
    seen: isObject(v.seen) ? Object.fromEntries(Object.entries(v.seen).filter((e): e is [string, string] => typeof e[1] === "string")) : {},
    ...(isObject(m) && typeof m.of === "string" && typeof m.text === "string" ? { message: { of: m.of, text: m.text } } : {}),
    sent: !Array.isArray(v.sent)
      ? []
      : v.sent.flatMap((s: unknown): SentReview[] => {
          const how = isObject(s) ? HOWS.find((h) => h === s.how) : undefined;
          if (!isObject(s) || how === undefined || typeof s.id !== "string" || typeof s.at !== "number" || typeof s.text !== "string") return [];
          return [{ id: s.id, at: s.at, how, text: s.text, comments: commentsFrom(s.comments) }];
        }),
  };
}

function load(termId: string): Review {
  try {
    return decode(window.localStorage.getItem(keyOf(termId)));
  } catch {
    return EMPTY;
  }
}

export function reviewOf(termId: string): Review {
  let r = reviews.get(termId);
  if (r === undefined) {
    r = load(termId);
    reviews.set(termId, r);
  }
  return r;
}

const isEmpty = (r: Review): boolean => r.comments.length === 0 && r.sent.length === 0 && r.message === undefined && Object.keys(r.seen).length === 0;

/** Write what is not in storage yet. */
export function flushReviews(): void {
  if (timer !== null) window.clearTimeout(timer);
  timer = null;
  let took = true;
  for (const termId of unsaved) {
    const r = reviewOf(termId);
    try {
      if (isEmpty(r)) window.localStorage.removeItem(keyOf(termId));
      else window.localStorage.setItem(keyOf(termId), JSON.stringify({ ...r, touched: Date.now() }));
    } catch {
      took = false;
    }
  }
  unsaved.clear();
  if (took === kept) return;
  kept = took;
  tell();
}

function onStorage(e: StorageEvent): void {
  if (e.key === null) reviews.clear();
  else if (!e.key.startsWith(REVIEW_PREFIX)) return;
  else {
    const termId = e.key.slice(REVIEW_PREFIX.length);
    if (unsaved.has(termId)) return;
    reviews.delete(termId);
  }
  tell();
}

function onHidden(): void {
  if (document.visibilityState === "hidden") flushReviews();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  if (!listening) {
    listening = true;
    window.addEventListener("storage", onStorage);
    window.addEventListener("pagehide", flushReviews);
    document.addEventListener("visibilitychange", onHidden);
  }
  return () => {
    readers.delete(reader);
    if (readers.size > 0) return;
    listening = false;
    flushReviews();
    window.removeEventListener("storage", onStorage);
    window.removeEventListener("pagehide", flushReviews);
    document.removeEventListener("visibilitychange", onHidden);
    // Nobody hears of another tab's change from now on: the next look reads storage again.
    if (kept) reviews.clear();
  };
}

/** Change the review of `termId`. `typing`: storage can wait until the typing rests. */
export function changeReview(termId: string, change: (now: Review) => Review, typing = false): void {
  const now = reviewOf(termId);
  const next = change(now);
  if (next === now) return;
  reviews.set(termId, next);
  unsaved.add(termId);
  if (typing) {
    if (timer !== null) window.clearTimeout(timer);
    timer = window.setTimeout(flushReviews, TYPING_MS);
  } else flushReviews();
  tell();
}

export function useReview(termId: string): Review {
  return useSyncExternalStore(subscribe, () => reviewOf(termId));
}

/** False: this browser does not let the page keep the comments beyond this load. */
export function useKept(): boolean {
  return useSyncExternalStore(subscribe, () => kept);
}

const without = (r: Review, id: string): Review => ({ ...r, comments: r.comments.filter((c) => c.id !== id) });

function put(r: Review, id: string, edit: (c: ReviewComment) => ReviewComment): Review {
  let moved = false;
  const comments = r.comments.map((c) => {
    if (c.id !== id) return c;
    const next = edit(c);
    if (next !== c) moved = true;
    return next;
  });
  return moved ? { ...r, comments } : r;
}

let counter = 0;
const newId = (): string => `${Date.now().toString(36)}-${(counter++).toString(36)}`;

/** Begin a comment. It has no text yet: closing its field without one takes it away again. */
export function beginComment(termId: string, base: ChangesBase, path: string, at: Anchor | null, copy?: CommentCopy): string {
  const id = newId();
  changeReview(termId, (r) => ({ ...r, comments: [...r.comments, { id, ...(copy === undefined ? {} : { copy }), base, path, at, text: "", draft: "" }] }));
  return id;
}

export function typeComment(termId: string, id: string, draft: string): void {
  changeReview(termId, (r) => put(r, id, (c) => ({ ...c, draft })), true);
}

function settled(c: ReviewComment, text: string): ReviewComment {
  const { draft: _typed, ...rest } = c;
  return { ...rest, text };
}

/** Save what is typed. An emptied comment is no comment. */
export function saveComment(termId: string, id: string): void {
  changeReview(termId, (r) => {
    const c = r.comments.find((x) => x.id === id);
    if (c === undefined) return r;
    const text = (c.draft ?? c.text).trim();
    return text === "" ? without(r, id) : put(r, id, (x) => settled(x, text));
  });
}

/** Leave the field: what was typed stays as it is, unsaved; nothing typed leaves nothing. */
export function leaveComment(termId: string, id: string): void {
  changeReview(termId, (r) => {
    const c = r.comments.find((x) => x.id === id);
    if (c === undefined || c.draft === undefined) return r;
    const typed = c.draft.trim();
    if (typed !== "" && typed !== c.text) return r;
    return c.text === "" ? without(r, id) : put(r, id, (x) => settled(x, c.text));
  });
}

export function deleteComment(termId: string, id: string): void {
  changeReview(termId, (r) => (r.comments.some((c) => c.id === id) ? without(r, id) : r));
}

/** Take a deletion back. */
export function restoreComment(termId: string, c: ReviewComment): void {
  changeReview(termId, (r) => (r.comments.some((x) => x.id === c.id) ? r : { ...r, comments: [...r.comments, c] }));
}

/** Where the lines of a comment are after its file was read again; null when they are not there any more. */
export function moveComment(termId: string, id: string, to: { from: number; to: number } | null): void {
  changeReview(termId, (r) =>
    put(r, id, (c) => {
      if (c.at === null) return c;
      if (to === null) return c.changed === true ? c : { ...c, changed: true };
      if (c.changed !== true && c.at.from === to.from && c.at.to === to.to) return c;
      const { changed: _was, ...rest } = c;
      return { ...rest, at: { ...c.at, from: to.from, to: to.to } };
    }),
  );
}

/** Keep an edited message; one that says what the comments say is no edit. */
export function editMessage(termId: string, of: string, text: string): void {
  changeReview(
    termId,
    (r) => {
      if (text !== of) return { ...r, message: { of, text } };
      const { message: _edited, ...rest } = r;
      return rest;
    },
    true,
  );
}

/** These comments went to the agent with `text`. */
export function markSent(termId: string, comments: readonly ReviewComment[], text: string, how: SentHow, at: number): void {
  const ids = new Set(comments.map((c) => c.id));
  changeReview(termId, (r) => {
    const { message: _sent, ...rest } = r;
    return {
      ...rest,
      comments: r.comments.filter((c) => !ids.has(c.id)),
      sent: [{ id: newId(), at, how, text, comments: [...comments] }, ...r.sent].slice(0, SENT_KEPT),
    };
  });
}

/** Take the comments of a sent message back among the open ones. What was sent stays sent. */
export function keepSent(termId: string, id: string): void {
  changeReview(termId, (r) => {
    const batch = r.sent.find((s) => s.id === id);
    if (batch === undefined) return r;
    const here = new Set(r.comments.map((c) => c.id));
    return { ...r, comments: [...r.comments, ...batch.comments.filter((c) => !here.has(c.id))], sent: r.sent.filter((s) => s.id !== id) };
  });
}

export const seenKey = (base: ChangesBase, path: string, copy: string | null = null): string => `${copy === null ? "" : `${copy}/`}${base}:${path}`;

/** A file as it is now: another value once it was written again, or once another part of it was committed. */
export function signatureOf(f: TermChangedFile): string {
  return [f.status, f.added ?? "", f.removed ?? "", f.count ?? "", f.stamp].join("|");
}

export function isSeen(r: Review, base: ChangesBase, f: TermChangedFile, copy: string | null = null): boolean {
  return r.seen[seenKey(base, f.path, copy)] === signatureOf(f);
}

export function setSeen(termId: string, base: ChangesBase, f: TermChangedFile, on: boolean, copy: string | null = null): void {
  changeReview(termId, (r) => {
    if (isSeen(r, base, f, copy) === on) return r;
    const key = seenKey(base, f.path, copy);
    // Set last: the oldest marks go first.
    const rest = Object.entries(r.seen).filter(([k]) => k !== key);
    return { ...r, seen: Object.fromEntries(on ? [...rest, [key, signatureOf(f)]].slice(-SEEN_KEPT) : rest) };
  });
}

/** A restarted terminal goes on under a new id, and so does its review. */
export function moveReview(from: string, to: string): void {
  const r = reviewOf(from);
  if (isEmpty(r)) return;
  changeReview(to, () => r);
  changeReview(from, () => EMPTY);
}

/** Drop the reviews nobody touched for a long time, but for the one on screen; other keys are never looked at. */
export function sweepReviews(now: number, shown: string): void {
  try {
    const old = Object.keys(window.localStorage).filter((key) => {
      if (!key.startsWith(REVIEW_PREFIX) || key === keyOf(shown)) return false;
      try {
        const v = JSON.parse(window.localStorage.getItem(key) ?? "null") as { touched?: unknown } | null;
        return typeof v?.touched !== "number" || now - v.touched > REVIEW_DAYS * 86_400_000;
      } catch {
        return true;
      }
    });
    for (const key of old) window.localStorage.removeItem(key);
  } catch {
    // Storage is blocked: there is nothing to sweep.
  }
}

/** Test seam: a page load. */
export function resetReviewsForTest(): void {
  if (timer !== null) window.clearTimeout(timer);
  timer = null;
  reviews.clear();
  unsaved.clear();
  kept = true;
}
