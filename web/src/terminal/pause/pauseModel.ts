// BPH-S3 — everything the pause surfaces decide, as pure functions (no React, no DOM, no clock, no fetch).
//
// The UI branches on `ended.reason` ONLY: "paused" is never derived from a missing process. A row with no
// `ended` fact (an older daemon, a legacy dead pane, a stale holder) is not touched by anything here, so
// the hub keeps showing it exactly as before.

import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import type { TermPauseCandidate } from "../../api/generated/TermPauseCandidate";
import type { TermPauseVeto } from "../../api/generated/TermPauseVeto";
import type { TermRow } from "../../api/terms";
import { termAsks } from "../asks";
import type { HubRow } from "../hub/termHub";
import { formatBytes, formatIdle, formatWhen, pauseCopy } from "./pauseCopy";

/** `exited with code N`, or `exited` when the code is not known: the overlay, the card and the lists say it the same way. */
export function exitText(exitCode: number | null | undefined): string {
  if (exitCode === null || exitCode === undefined) return "exited";
  return `exited with code ${exitCode}`;
}

/** What an ended row can be: paused (calm), killed (a warning), restarted (the machine went, and it can come back), ended (neutral). */
export type EndedKind = "paused" | "killed" | "restarted" | "ended";

/** The kind of an ended row, or null when the row carries no `ended` fact. */
export function endedKind(term: Pick<TermRow, "ended">): EndedKind | null {
  const e = term.ended;
  if (e === undefined) return null;
  switch (e.reason) {
    case "paused_memory":
    case "paused_manual":
      return "paused";
    case "oom_kill":
      return "killed";
    case "host_restart":
      return "restarted";
    default:
      return "ended";
  }
}

export const isPausedRow = (term: Pick<TermRow, "ended">): boolean => endedKind(term) === "paused";
export const isKilledRow = (term: Pick<TermRow, "ended">): boolean => endedKind(term) === "killed";

/**
 * Resume is offered whenever the daemon says it is available, for any ended reason except a plain exit
 * (`signal`, `failed` and `unknown` rows read "Ended" but still get Resume). Never while the holder is not answering.
 */
export function canResume(term: Pick<TermRow, "ended" | "unresponsive">): boolean {
  const e = term.ended;
  return e !== undefined && e.reason !== "exited" && e.resume.available === true && term.unresponsive !== true;
}

/** Start-fresh is offered when resume is unavailable but the folder is known to exist. */
export function canStartFresh(term: Pick<TermRow, "ended">): boolean {
  const e = term.ended;
  return e !== undefined && e.resume.available === false && e.resume.unavailable !== "cwd_missing" && e.resume.cwd !== null && e.resume.cwd !== "";
}

/** The hub row's second line for a paused, a killed or a restarted row; null for any other row. */
export function endedLine(term: Pick<TermRow, "ended">, nowMs: number): string | null {
  const e = term.ended;
  const k = endedKind(term);
  if (e === undefined || k === null) return null;
  if (k === "paused") return pauseCopy.pausedLine(formatWhen(e.at_unix, nowMs), formatIdle(e.idle_secs), formatBytes(e.freed_bytes_est));
  if (k === "killed") return pauseCopy.killedLine(formatWhen(e.at_unix, nowMs), formatBytes(e.memory?.peak_bytes ?? e.memory?.anon_bytes));
  if (k === "restarted") return pauseCopy.restartedLine(formatWhen(e.at_unix, nowMs));
  return null;
}

export interface HubGroups {
  live: HubRow[];
  paused: HubRow[];
  killed: HubRow[];
  /** They were open when the machine restarted or its user logged out. */
  restarted: HubRow[];
  ended: HubRow[];
}

/**
 * Split ordered hub rows into the groups, keeping each group's order. Live = anything not ended.
 * Group order on the page: what a restart took, Needs you / Running (live), Paused, Stopped by the
 * out-of-memory killer, Ended.
 */
export function groupHub(rows: readonly HubRow[], isEnded: (r: HubRow) => boolean): HubGroups {
  const out: HubGroups = { live: [], paused: [], killed: [], restarted: [], ended: [] };
  for (const r of rows) {
    if (!isEnded(r)) out.live.push(r);
    else {
      const k = endedKind(r.term);
      if (k === "paused") out.paused.push(r);
      else if (k === "killed") out.killed.push(r);
      else if (k === "restarted") out.restarted.push(r);
      else out.ended.push(r);
    }
  }
  return out;
}

/** The paused group is expanded while any row is younger than 24 h, else collapsed with its count. */
export function pausedGroupOpen(rows: readonly HubRow[], nowMs: number): boolean {
  const cut = Math.floor(nowMs / 1000) - 24 * 3600;
  return rows.some((r) => (r.term.ended?.at_unix ?? 0) > cut);
}

/** Seconds left of a planned pause's warn window, or null when the row is not in one (clamped at 0). */
export function pausingSecsLeft(term: Pick<TermRow, "pausing">, nowMs: number): number | null {
  const p = term.pausing;
  if (p === undefined || p.phase !== "planned") return null;
  return Math.max(0, p.deadline_unix - Math.floor(nowMs / 1000));
}

/** True while a pause is being carried out (the stop is in flight): "Pausing...", no Keep button. */
export function isPausingNow(term: Pick<TermRow, "pausing">): boolean {
  return term.pausing !== undefined && term.pausing.phase !== "planned";
}

/** Rows of one group that can come back, in the order shown: what "Resume all" and "Reopen all" act on. */
export function resumeAllTargets(rows: readonly HubRow[]): string[] {
  return rows.filter((r) => canResume(r.term)).map((r) => r.term.id);
}

/** "Resume all" is offered only while memory is calm, and only with at least two rows to resume. */
export function resumeAllOffered(mem: TermMemoryView | null | undefined, targets: readonly string[]): boolean {
  return mem !== null && mem !== undefined && mem.state === "calm" && targets.length >= 2;
}

export type StripTone = "calm" | "rising" | "tight";

export interface StripModel {
  tone: StripTone;
  /** The one-line status, exact design copy. */
  text: string;
  /** Present while the brake is engaged: the strip says pausing is on hold. */
  brake: string | null;
}

/** Share of memory in use, rounded; null when the daemon did not report a total. */
export function usedPercent(mem: Pick<TermMemoryView, "mem_total_bytes" | "mem_available_bytes">): number | null {
  const t = mem.mem_total_bytes;
  if (t === null || t <= 0 || mem.mem_available_bytes === null) return null;
  return Math.min(100, Math.max(0, Math.round((1 - mem.mem_available_bytes / t) * 100)));
}

export function stripModel(mem: TermMemoryView): StripModel {
  const brake = mem.brake ? pauseCopy.stripBrake : null;
  if (mem.state === "tight") {
    const text =
      mem.mode === "on" ? pauseCopy.stripTightOn : mem.mode === "dry_run" ? pauseCopy.stripTightShowOnly : pauseCopy.stripTightOff;
    return { tone: "tight", text, brake };
  }
  if (mem.state === "rising") return { tone: "rising", text: pauseCopy.stripRising, brake };
  return {
    tone: "calm",
    text: pauseCopy.stripCalm(usedPercent(mem), formatBytes(mem.mem_available_bytes), mem.sessions),
    brake,
  };
}

/** The candidate chip's text: the veto word's chip, "eligible" when there is none. */
export function statusWord(c: Pick<TermPauseCandidate, "eligible" | "veto">): string {
  if (c.eligible) return pauseCopy.status.eligible;
  return pauseCopy.status[c.veto ?? "unknown"];
}

/** Whether a candidate is pinned (the daemon's `keep_running` veto). */
export const isKeptCandidate = (c: Pick<TermPauseCandidate, "veto">): boolean => c.veto === "keep_running";

/** The queue shown under the strip: at most three rows, eligible ones first, then the vetoed ones. */
export function queueRows(cands: readonly TermPauseCandidate[]): TermPauseCandidate[] {
  const eligible = cands.filter((c) => c.eligible);
  const rest = cands.filter((c) => !c.eligible);
  return [...eligible, ...rest].slice(0, 3);
}

/** What a ledger act's kind word means for the Last acts list. */
export type ActOutcome = "paused" | "would_pause" | "cancelled" | "failed" | "unknown";
export function actOutcome(kind: string): ActOutcome {
  switch (kind) {
    case "pause":
      return "paused";
    case "would_pause":
      return "would_pause";
    case "pause_cancelled":
      return "cancelled";
    case "pause_failed":
      return "failed";
    default:
      return "unknown";
  }
}

export type { TermPauseVeto };

/** A row can be paused by hand: live, a harness, not already pausing, answering. */
export function canPauseNow(term: Pick<TermRow, "ended" | "pausing" | "pane_dead" | "stale" | "harness" | "unresponsive">): boolean {
  return term.ended === undefined && term.pausing === undefined && term.unresponsive !== true && !term.pane_dead && !term.stale && typeof term.harness === "string" && term.harness !== "";
}

/**
 * A manual pause needs the operator's confirm when the session is working, stalled or blocked. `liveState` and
 * `liveBlocked` are the live row's; a null state means there is none.
 */
export function pauseNeedsConfirm(term: Pick<TermRow, "state" | "blocked">, liveState?: string | null, liveBlocked?: boolean): boolean {
  if (liveState === null || liveState === undefined) {
    return term.state === "working" || term.state === "stalled" || termAsks(term, null) || liveBlocked === true;
  }
  return liveState === "working" || liveState === "stalled" || liveBlocked === true;
}

/** Tab-bar mark: ids of killed rows the operator has not seen yet. */
export function unseenKilled(rows: readonly Pick<TermRow, "id" | "ended">[] | undefined, seen: ReadonlySet<string>): string[] {
  if (rows === undefined) return [];
  return rows.filter((r) => isKilledRow(r) && !seen.has(r.id)).map((r) => r.id);
}
