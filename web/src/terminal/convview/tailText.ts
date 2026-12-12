// TAILSPA - the words the Conversation view says about the live tail. Pure: no React, no DOM, never a
// byte of transcript (the closed texts below plus numbers).

import type { FooterKind } from "./convState";

/** The desktop working banner while the live tail shows the answer. */
export const TAIL_BANNER = "The answer is still being written; it is shown live in the list.";

/** The mark on the turn still being written. */
export const IN_PROGRESS = "in progress";
/** Title and accessible name of a disabled copy button on that turn. */
export const IN_PROGRESS_COPY_TITLE = "turn still in progress";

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
 *  - working and the tail answered: the live line (the capture's age is not what the reader needs);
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
