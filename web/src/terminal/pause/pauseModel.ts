// BPH-S3 — everything the pause surfaces decide, as pure functions (no React, no DOM, no clock, no fetch).
//
// The UI branches on `ended.reason` ONLY: "paused" is never derived from a missing process. A row with no
// `ended` fact (an older daemon, a legacy dead pane, a stale holder) is not touched by anything here, so
// the hub keeps showing it exactly as before.

import type { CandidateStatus } from "../../api/generated/CandidateStatus";
import type { MemoryCandidate } from "../../api/generated/MemoryCandidate";
import type { TermMemoryResponse } from "../../api/generated/TermMemoryResponse";
import type { TermRow } from "../../api/terms";
import type { HubRow } from "../hub/termHub";
import { formatBytes, formatClock, formatIdle, pauseCopy } from "./pauseCopy";

/** The three words an ended row can be: calm, warning, neutral. */
export type EndedKind = "paused" | "killed" | "ended";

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
    default:
      return "ended";
  }
}

export const isPausedRow = (term: Pick<TermRow, "ended">): boolean => endedKind(term) === "paused";
export const isKilledRow = (term: Pick<TermRow, "ended">): boolean => endedKind(term) === "killed";

/** Resume is offered for a paused or killed row whose resume facts say it is available. Never for a plain exit. */
export function canResume(term: Pick<TermRow, "ended">): boolean {
  const k = endedKind(term);
  return (k === "paused" || k === "killed") && term.ended?.resume.available === true;
}

/** Start-fresh is offered when resume is unavailable but the folder is known to exist. */
export function canStartFresh(term: Pick<TermRow, "ended">): boolean {
  const e = term.ended;
  return e !== undefined && e.resume.available === false && e.resume.unavailable !== "cwd_missing" && e.resume.cwd !== "";
}

/** The hub row's second line for a paused or killed row; null for any other row. */
export function endedLine(term: Pick<TermRow, "ended">): string | null {
  const e = term.ended;
  const k = endedKind(term);
  if (e === undefined || k === null) return null;
  if (k === "paused") return pauseCopy.pausedLine(formatClock(e.at_unix), formatIdle(e.idle_secs), formatBytes(e.freed_bytes_est));
  if (k === "killed") return pauseCopy.killedLine(formatClock(e.at_unix), formatBytes(e.memory?.peak_bytes ?? e.memory?.anon_bytes));
  return null;
}

/** The hub's accessible name for an ended row's state word. */
export function endedWord(kind: EndedKind): string {
  return kind === "paused" ? "paused" : kind === "killed" ? "stopped by the out-of-memory killer" : "ended";
}

export interface HubGroups {
  live: HubRow[];
  paused: HubRow[];
  killed: HubRow[];
  ended: HubRow[];
}

/**
 * Split ordered hub rows into the four groups, keeping each group's order. Live = anything not ended.
 * Group order on the page: Needs you / Running (live), Paused, Stopped by the out-of-memory killer, Ended.
 */
export function groupHub(rows: readonly HubRow[], isEnded: (r: HubRow) => boolean): HubGroups {
  const out: HubGroups = { live: [], paused: [], killed: [], ended: [] };
  for (const r of rows) {
    if (!isEnded(r)) out.live.push(r);
    else {
      const k = endedKind(r.term);
      if (k === "paused") out.paused.push(r);
      else if (k === "killed") out.killed.push(r);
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

/** Seconds left of a pause warn window, or null when the row is not in one (clamped at 0). */
export function pausingSecsLeft(term: Pick<TermRow, "pausing">, nowMs: number): number | null {
  const p = term.pausing;
  if (p === undefined) return null;
  return Math.max(0, p.deadline_unix - Math.floor(nowMs / 1000));
}

/** Rows a "Resume all" would resume: paused, resumable, in the order shown. Killed rows are never swept in. */
export function resumeAllTargets(paused: readonly HubRow[]): string[] {
  return paused.filter((r) => canResume(r.term)).map((r) => r.term.id);
}

/** "Resume all" is offered only while memory is calm, and only with at least two rows to resume. */
export function resumeAllOffered(mem: TermMemoryResponse | null | undefined, targets: readonly string[]): boolean {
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
export function usedPercent(mem: Pick<TermMemoryResponse, "mem_total_bytes" | "mem_available_bytes">): number | null {
  const t = mem.mem_total_bytes;
  if (t === undefined || t <= 0) return null;
  return Math.min(100, Math.max(0, Math.round((1 - mem.mem_available_bytes / t) * 100)));
}

export function stripModel(mem: TermMemoryResponse): StripModel {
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

/** The candidate chip's text. */
export function statusWord(s: CandidateStatus): string {
  return pauseCopy.status[s];
}

/** The queue shown under the strip: at most three rows, eligible ones first, then the vetoed ones. */
export function queueRows(cands: readonly MemoryCandidate[]): MemoryCandidate[] {
  const eligible = cands.filter((c) => c.status === "eligible");
  const rest = cands.filter((c) => c.status !== "eligible");
  return [...eligible, ...rest].slice(0, 3);
}

/** A row can be paused by hand: live, a harness, not already pausing. */
export function canPauseNow(term: Pick<TermRow, "ended" | "pausing" | "pane_dead" | "stale" | "harness">): boolean {
  return term.ended === undefined && term.pausing === undefined && !term.pane_dead && !term.stale && typeof term.harness === "string" && term.harness !== "";
}

/** A manual pause needs the operator's confirm when the session is working, stalled or blocked. */
export function pauseNeedsConfirm(term: Pick<TermRow, "state" | "blocked">, liveState?: string | null, liveBlocked?: boolean): boolean {
  const s = liveState ?? term.state ?? null;
  return s === "working" || s === "stalled" || term.blocked === true || liveBlocked === true;
}

/** Tab-bar mark: ids of killed rows the operator has not seen yet. */
export function unseenKilled(rows: readonly Pick<TermRow, "id" | "ended">[] | undefined, seen: ReadonlySet<string>): string[] {
  if (rows === undefined) return [];
  return rows.filter((r) => isKilledRow(r) && !seen.has(r.id)).map((r) => r.id);
}
