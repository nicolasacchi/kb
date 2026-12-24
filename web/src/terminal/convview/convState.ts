// CVVIEW - pure state of the Conversation view that is not geometry: the
// footer's state, the stale-capture rule, the copy texts and the bounded raw
// result. No React, no DOM, no xterm.

import type { CaptureNote } from "../../api/generated/CaptureNote";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { Turn } from "../../api/generated/Turn";
import { agentName } from "../harnessCaps";
import { captureMtime } from "../rail/conversationRows";
import { DEFAULT_KIND_STATES, KIND_CHIPS, type KindStates } from "./convKinds";

/** A human-held row whose newest capture is older than this (seconds) is "stale". */
export const STALE_CAPTURE_SECS = 120;
/**
 * CVPHONE2: a PHONE view shorter than this (px) is "compact": the Latest row, the footer and the working
 * banner are hidden and the toolbar is one 32 px row, so a short view (the soft keyboard up) keeps room to
 * scroll. One home for the CSS (`convview.css`, `[data-compact]`), `ConvView` and the phone's geometry gate.
 */
export const CONV_COMPACT_BELOW_PX = 200;
/** The compact toolbar row, border included (px). */
export const CONV_COMPACT_BAR_PX = 32;
/** The compact list's top and bottom padding together (px). */
export const CONV_COMPACT_LIST_PAD_PX = 8;
/** One list line in px at the phone's default 12 px font (line-height 1.5, rounded up for the rows' gaps). */
export const CONV_LINE_PX = 20;
/** The smallest compact view that still scrolls: the bar, the list padding and two list lines. */
export const CONV_COMPACT_MIN_PX = CONV_COMPACT_BAR_PX + CONV_COMPACT_LIST_PAD_PX + 2 * CONV_LINE_PX;

/** "Show full result" never mounts more than this many characters. */
export const RAW_CAP_CHARS = 200_000;

type LiveLike = Pick<LiveStatusRow, "holder" | "since_unix" | "blocked"> & {
  last_line?: string;
  state?: LiveStatusRow["state"];
  /** CAPFIX: only `status.capture` is read. */
  status?: { capture?: CaptureNote };
};

/**
 * Stale = the live row is human-held (the turn ended) and the last capture is
 * older than the turn's end by more than STALE_CAPTURE_SECS: no capture landed.
 * An unparsable capture gen is never stale (nothing to compare).
 */
export function isStaleCapture(row: LiveLike | undefined, captureGen: string | undefined): boolean {
  if (!row || !captureGen || row.holder !== "human") return false;
  const t = captureMtime(captureGen);
  return t !== null && row.since_unix - t > STALE_CAPTURE_SECS;
}

export type FooterKind = "blocked" | "capture-refused" | "working" | "stalled" | "stale" | "idle";

/** CAPFIX: the note when the daemon says the newest capture was refused or failed (an `ok` note is none). */
export function captureFailure(row: LiveLike | undefined): CaptureNote | undefined {
  const c = row?.status?.capture;
  return c && (c.state === "refused" || c.state === "failed") ? c : undefined;
}

/** The agent holds the turn and is working (an absent state keeps the pre-state behaviour). */
export function isWorkingRow(row: LiveLike | undefined): boolean {
  return row?.holder === "agent" && (row.state === undefined || row.state === "working");
}

export function footerKind(row: LiveLike | undefined, captureGen: string | undefined): FooterKind {
  if (row?.blocked) return "blocked";
  if (captureFailure(row)) return "capture-refused";
  if (row?.holder === "agent") {
    // "In progress" only for a row that is actually working; an absent state keeps the
    // pre-state behaviour. A presumed-ended row is not live: it reads like an idle one.
    if (row.state === undefined || row.state === "working") return "working";
    if (row.state === "stalled") return "stalled";
  }
  return isStaleCapture(row, captureGen) ? "stale" : "idle";
}

/** The footer line for a blocked session, naming the running agent. */
export function blockedFooter(harness: string): string {
  return `${agentName(harness)} is waiting for you in the terminal`;
}
/** The same where no terminal is on show: the question stands under the conversation. */
export function askingFooter(harness: string): string {
  return `${agentName(harness)} is waiting for your answer`;
}
export const BLOCKED_FOOTER = blockedFooter("claude");
export const WORKING_BANNER = "The current answer is only in the terminal.";
/** The phone's banner: one short line beside the working mark, no button. */
export const WORKING_BANNER_PHONE = "Answer in progress";

/** The phone's chip and Latest counts cap at "99+" so a control never outgrows its cell. */
export function chipCount(n: number): string {
  return n > 99 ? "99+" : String(n);
}

/** The raw result as mounted in the bounded `<pre>`. */
export function cappedRaw(raw: string): { text: string; truncated: boolean } {
  return raw.length > RAW_CAP_CHARS ? { text: raw.slice(0, RAW_CAP_CHARS), truncated: true } : { text: raw, truncated: false };
}

/** Assistant `Prose.text` of one turn; tool output is never part of it. Empty for a human turn. */
export function answerText(turn: Turn): string {
  if (turn.role === "human") return "";
  const out: string[] = [];
  for (const it of turn.items) if (it.item === "Prose") out.push(it.text);
  return out.join("\n\n");
}

/** What the operator typed in one human turn (prose and slash commands). */
export function promptText(turn: Turn): string {
  if (turn.role !== "human") return "";
  const out: string[] = [];
  for (const it of turn.items) {
    if (it.item === "Prose") out.push(it.text);
    else if (it.item === "Command") out.push(it.args ? `${it.name} ${it.args}` : it.name);
  }
  return out.join("\n\n");
}

/**
 * Stored kind states over the defaults; an unknown value falls back to the default, and so does a
 * kind the stored record does not have (CVRICH1: a record from before the Thinking chip reads folded).
 */
export function statesFromPrefs(stored: Readonly<Record<string, string>>): KindStates {
  const out: KindStates = { ...DEFAULT_KIND_STATES };
  for (const k of KIND_CHIPS) {
    const v = stored[k];
    if (v === "open" || v === "folded") out[k] = v;
  }
  return out;
}

/** A wheel event's vertical delta in CSS pixels (deltaMode 1 = lines, 2 = pages). */
export function wheelDeltaPx(e: { deltaY: number; deltaMode: number }, pagePx: number): number {
  if (e.deltaMode === 1) return e.deltaY * 16;
  if (e.deltaMode === 2) return e.deltaY * pagePx;
  return e.deltaY;
}
