// CONVRAIL — pure helpers for the Conversation rail: filter, excerpt,
// freshness text, copy text and the reader href. No React, no fetching.

import type { CaptureNote } from "../../api/generated/CaptureNote";
import type { ConvRow } from "../../api/generated/ConvRow";
import { artifactHref } from "../../lib/artifactHref";

export type ConvFilter = "all" | "questions" | "answers" | "bookmarks";

export const CONV_FILTERS: readonly ConvFilter[] = ["all", "questions", "answers", "bookmarks"];

const NO_IDS: ReadonlySet<string> = new Set();

/**
 * questions = rows with at least one ask; answers = rows with a final answer;
 * bookmarks = rows whose turn id is in `bookmarked` (CONV2, browser-local).
 */
export function filterRows(rows: readonly ConvRow[], filter: ConvFilter, bookmarked: ReadonlySet<string> = NO_IDS): ConvRow[] {
  if (filter === "bookmarks") return rows.filter((r) => bookmarked.has(r.id));
  if (filter === "questions") return rows.filter((r) => r.asks.length > 0);
  if (filter === "answers") return rows.filter((r) => r.answer !== null);
  return [...rows];
}

export const ANSWER_EXCERPT_CHARS = 280;

/** A bounded excerpt: whitespace runs collapsed, cut at a word edge with an ellipsis. */
export function excerpt(text: string, max: number = ANSWER_EXCERPT_CHARS): string {
  const flat = text.replace(/\s+/g, " ").trim();
  if (flat.length <= max) return flat;
  const cut = flat.slice(0, max);
  const sp = cut.lastIndexOf(" ");
  return `${(sp > max * 0.6 ? cut.slice(0, sp) : cut).trimEnd()}…`;
}

/**
 * The session's last-event time (unix SECONDS, `sessions.ended_at`; the
 * capture file mtime only when no event time exists), parsed from the
 * server's `capture_gen` (`"{time}-{turns_total}"`). null when unparsable or 0.
 */
export function captureMtime(captureGen: string): number | null {
  const m = /^(\d+)-\d+$/.exec(captureGen);
  if (!m) return null;
  const n = Number(m[1]);
  return Number.isSafeInteger(n) && n > 0 ? n : null;
}

/** "As of last capture, N min ago" with hour/day scaling; never claims liveness. */
export function freshnessText(captureGen: string, nowMs: number): string {
  const t = captureMtime(captureGen);
  if (t === null) return "Capture time unknown";
  return `As of last capture, ${agoText(Math.max(0, Math.floor(nowMs / 1000) - t))}`;
}

function agoText(secs: number): string {
  if (secs < 60) return "just now";
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  if (secs < 86_400) return `${Math.floor(secs / 3600)} h ago`;
  return `${Math.floor(secs / 86_400)} d ago`;
}

/** CAPFIX: "Last capture N min ago" (the refusal footer's tail); "Last capture time unknown" when unparsable. */
export function lastCaptureAgo(captureGen: string, nowMs: number): string {
  const t = captureMtime(captureGen);
  if (t === null) return "Last capture time unknown";
  return `Last capture ${agoText(Math.max(0, Math.floor(nowMs / 1000) - t))}`;
}

/**
 * CAPFIX: the Conversation footer when the daemon says the newest capture was refused or failed. Content-free
 * words only (the closed state/reason pair), never any transcript text.
 */
export function captureFailureText(note: Pick<CaptureNote, "state" | "reason">, captureGen: string, nowMs: number): string {
  const head =
    note.state === "failed"
      ? "Capture failed."
      : note.reason === "over_cap"
        ? "Capture refused: transcript over the cap and could not be segmented."
        : "Capture refused.";
  return `${head} ${lastCaptureAgo(captureGen, nowMs)}`;
}

export const LIVE_CAPTURE_HINT = "Live capture may be off: new turns appear after the next capture.";

/** "N of M turns loaded": N distinct held rows, M the newest window's total. */
export function loadedCaption(loaded: number, total: number): string {
  return `${loaded} of ${Math.max(total, loaded)} turns loaded`;
}

/** Plain text of one turn for the clipboard: the prompt and answer EXCERPTS the wire carries, blank-line separated. */
export function copyText(row: ConvRow): string {
  return row.answer === null ? row.prompt : `${row.prompt}\n\n${row.answer}`;
}

/** The reader URL at one turn (`?turn=t-<uuid12>` is used verbatim by the reader). */
export function jumpHref(kb: string, sourceRelative: string, turnId: string): string {
  return artifactHref(kb, sourceRelative, { turn: turnId });
}
