// TAILSPA - the words the Conversation view says about the live tail. Pure: no React, no DOM, never a
// byte of transcript (the closed texts below plus numbers).

import type { TailResult, TailTurnWire, TailWriting } from "../../api/convTail";
import type { FooterKind } from "./convState";

/** The desktop working banner while the live tail is on. True with and without the words being written. */
export const TAIL_BANNER = "The agent is still working. What it writes shows here as it comes in.";

/** The mark on the turn still being written. */
export const IN_PROGRESS = "in progress";
/** Title and accessible name of a disabled copy button on that turn. */
export const IN_PROGRESS_COPY_TITLE = "turn still in progress";
/** Title of a disabled "From here" on such a message. */
export const IN_PROGRESS_FROM_TITLE = "This message is not written down yet";

/** The mark on the message that is being written and is in no transcript yet. */
export const UNFINISHED = "unfinished";
/** Under a message that is longer than what is known of it. */
export const WRITING_CUT = "This message is longer. The rest shows when it is finished.";
/** An empty list while the first answer is on its way. */
export const FIRST_ANSWER = "The first answer shows here as soon as it is written.";

/** "24 s", "1 min 5 s", "2 h 3 min". */
export function spanText(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s} s`;
  if (s < 3_600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3_600)} h ${Math.floor((s % 3_600) / 60)} min`;
}

/**
 * The tool that runs now: called at the end of the turn that is open and without a result. Text after a
 * call means the agent went on without it.
 */
export function runningTool(turns: readonly TailTurnWire[]): string | null {
  const last = turns[turns.length - 1];
  if (!last || !last.provisional || last.role === "human") return null;
  const names: string[] = [];
  for (let i = last.items.length - 1; i >= 0; i -= 1) {
    const it = last.items[i];
    if (it.item === "Prose" || it.item === "Thinking") break;
    if (it.item === "ToolCall" && it.result === null) names.push(it.name);
    else if (it.item === "KbCommand" && it.result_view === null) names.push("kb");
  }
  return names.length === 0 ? null : names.length === 1 ? names[0] : `${names.length} tools`;
}

/** What the agent does now, and since how long at the moment the answer came (seconds). */
export interface LiveNow {
  what: string;
  secs: number;
}

/**
 * What a working agent does now. A tool without a result has run since the agent's newest entry. Else the
 * model writes, since the newest entry of all, or since the prompt (`sinceUnix`, the live row's) if that is
 * newer. Every age is a difference of two times of the daemon's side, so the browser's clock does not
 * matter; only before there is a transcript there is nothing but the prompt to count from. Null when the
 * daemon says no times (an older one, or no live tail).
 */
export function liveNow(r: TailResult | undefined, writing: TailWriting | undefined, sinceUnix: number | undefined, receivedAt: number): LiveNow | null {
  if (writing) return { what: "Writing", secs: writing.secs };
  if (!r) return null;
  if (!r.available) {
    return r.reason === "not-found" && sinceUnix !== undefined ? { what: "Writing", secs: receivedAt / 1000 - sinceUnix } : null;
  }
  if (r.lastEntryUnix === undefined) return null;
  const tool = runningTool(r.turns);
  if (tool !== null) return { what: `Running ${tool}`, secs: r.asOfUnix - (r.lastAnswerUnix ?? r.lastEntryUnix) };
  return { what: "Writing", secs: r.asOfUnix - Math.max(r.lastEntryUnix, sinceUnix ?? 0) };
}

/** "Writing for 24 s", counted on from the moment the answer came. */
export function liveNowText(now: LiveNow, receivedAt: number, nowMs: number): string {
  return `${now.what} for ${spanText(Math.max(0, now.secs) + Math.max(0, nowMs - receivedAt) / 1000)}`;
}

/** What the tail knew when it last answered. */
export interface TailFooter {
  /** The answer's `as_of_unix` (seconds). */
  asOfUnix: number;
}

/** "Live" within two seconds of the read, else "Live - N s behind" (minutes past a minute). */
export function liveText(asOfUnix: number, nowMs: number): string {
  const behind = Math.max(0, Math.floor(nowMs / 1000) - asOfUnix);
  if (behind < 2) return "Live";
  if (behind < 60) return `Live - ${behind} s behind`;
  return `Live - ${Math.floor(behind / 60)} min behind`;
}

/**
 * The footer line with the tail in view. `base` is the line the view would show without a tail.
 *  - working and the tail answered: the live line (the capture's age is not what the reader needs), where
 *    the daemon does not say what the agent does now (`liveNow`);
 *  - a refused or failed capture keeps its text and adds that the tail is on (for an over-cap session
 *    the tail is the only fresh source);
 *  - everything else (idle, stale, stalled, blocked, no tail) is `base`, byte for byte.
 */
export function tailFooterText(kind: FooterKind, base: string, tail: TailFooter | null, working: boolean, nowMs: number): string {
  if (!tail || !working) return base;
  if (kind === "working") return liveText(tail.asOfUnix, nowMs);
  if (kind === "capture-refused") return `${base}. Live tail on`;
  return base;
}

/** The honest line under a gap: the newer turns cannot be joined to the capture and are not drawn. */
export function gapLine(hidden: number): string {
  return hidden > 0
    ? `At least ${hidden} newer ${hidden === 1 ? "turn" : "turns"} not shown until the next capture`
    : "Newer turns are not shown until the next capture";
}
