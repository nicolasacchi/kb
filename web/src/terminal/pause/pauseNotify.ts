// BPH-S3 — what the app-wide notifier says about pauses, as pure functions (no React, no clock, no fetch).
//
// Inputs are snapshots the host already holds (the shared `["terms"]` rows and `["term","memory"]`); outputs
// are notes the host turns into toasts. Rules (design 9.3): a pause by policy says its name and what it
// freed, batched when several land together; the out-of-memory killer is louder and never folded; a manual
// pause says nothing but the row; "nothing idle can be paused" is said once per episode; dry-run says
// "Would pause" at most once per 10 minutes. First snapshot is a baseline: never an event.

import type { TermEndedBy } from "../../api/generated/TermEndedBy";
import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import { formatBytes, formatIdle, pauseCopy } from "./pauseCopy";
import { actOutcome, type EndedKind } from "./pauseModel";

/** TITLE_MAX of the terminal notifier: one clipped name, never a long label. */
const NAME_MAX = 60;
export function clipName(s: string, max: number = NAME_MAX): string {
  const a = Array.from(s);
  return a.length <= max ? s : a.slice(0, max - 1).join("") + "…";
}

export interface PauseSnap {
  id: string;
  /** null = the row is not ended. */
  kind: EndedKind | null;
  by: TermEndedBy | null;
  name: string;
  freedBytes: number | undefined;
  usedBytes: number | undefined;
}

export type PauseNote =
  | { kind: "paused"; id: string; name: string; freedBytes: number | undefined }
  | { kind: "killed"; id: string; name: string; usedBytes: number | undefined }
  | { kind: "paused_many"; n: number };

/** Rows that turned paused (not by the operator) or killed between two snapshots, in snapshot order. */
export function derivePauseNotes(prev: readonly PauseSnap[] | null, next: readonly PauseSnap[]): PauseNote[] {
  if (prev === null) return [];
  const before = new Map<string, PauseSnap>();
  for (const p of prev) if (!before.has(p.id)) before.set(p.id, p);
  const seen = new Set<string>();
  const out: PauseNote[] = [];
  for (const r of next) {
    if (seen.has(r.id)) continue;
    seen.add(r.id);
    const p = before.get(r.id);
    // Appeared in this snapshot, or was already ended: baseline only.
    if (p === undefined || p.kind !== null) continue;
    if (r.kind === "paused" && r.by !== "operator") out.push({ kind: "paused", id: r.id, name: r.name, freedBytes: r.freedBytes });
    else if (r.kind === "killed") out.push({ kind: "killed", id: r.id, name: r.name, usedBytes: r.usedBytes });
  }
  return out;
}

/** Several pauses landing together become one line; kills are never folded. */
export function foldPauseNotes(notes: readonly PauseNote[]): PauseNote[] {
  const paused = notes.filter((n) => n.kind === "paused");
  if (paused.length < 2) return [...notes];
  return [...notes.filter((n) => n.kind !== "paused"), { kind: "paused_many", n: paused.length }];
}

export function pauseNoteText(n: PauseNote): string {
  switch (n.kind) {
    case "paused":
      return pauseCopy.notifyPaused(clipName(n.name), formatBytes(n.freedBytes));
    case "killed":
      return pauseCopy.notifyKilled(clipName(n.name), formatBytes(n.usedBytes));
    case "paused_many":
      return pauseCopy.notifyPausedMany(n.n);
  }
}

export interface MemNoteState {
  baselined: boolean;
  nothingIdleShown: boolean;
  /** Newest would_pause act (unix s) already considered. */
  seenWouldAt: number;
  /** When a "Would pause" was last shown (unix s), 0 = never. */
  lastWouldShownAt: number;
}

export const INITIAL_MEM_NOTE_STATE: MemNoteState = { baselined: false, nothingIdleShown: false, seenWouldAt: 0, lastWouldShownAt: 0 };

export const WOULD_PAUSE_GAP_SECS = 600;

export type MemNote =
  | { kind: "nothing_idle" }
  | { kind: "would"; id: string; idleSecs: number | undefined; anonBytes: number | undefined };

function newestWould(mem: TermMemoryView): { at: number; term: string } | null {
  let best: { at: number; term: string } | null = null;
  for (const a of mem.last_acts) {
    if (actOutcome(a.kind) === "would_pause" && (best === null || a.at_unix > best.at)) best = { at: a.at_unix, term: a.term };
  }
  return best;
}

/** Advance the memory-note state with a fresh read. The first read is a baseline: it never notes. */
export function nextMemoryNotes(state: MemNoteState, mem: TermMemoryView, nowSec: number): { state: MemNoteState; notes: MemNote[] } {
  const would = newestWould(mem);
  if (!state.baselined) {
    return {
      state: {
        baselined: true,
        nothingIdleShown: mem.state === "tight" && mem.nothing_idle,
        seenWouldAt: would?.at ?? 0,
        lastWouldShownAt: 0,
      },
      notes: [],
    };
  }
  const notes: MemNote[] = [];
  let { nothingIdleShown, seenWouldAt, lastWouldShownAt } = state;
  if (mem.state === "calm") nothingIdleShown = false;
  else if (mem.state === "tight" && mem.nothing_idle && !nothingIdleShown) {
    nothingIdleShown = true;
    notes.push({ kind: "nothing_idle" });
  }
  if (mem.mode === "dry_run" && would !== null && would.at > seenWouldAt) {
    seenWouldAt = would.at;
    if (nowSec - lastWouldShownAt >= WOULD_PAUSE_GAP_SECS) {
      lastWouldShownAt = nowSec;
      const c = mem.candidates.find((x) => x.id === would.term);
      notes.push({ kind: "would", id: would.term, idleSecs: c?.idle_secs, anonBytes: c?.anon_bytes });
    }
  }
  return { state: { baselined: true, nothingIdleShown, seenWouldAt, lastWouldShownAt }, notes };
}

export function memNoteText(n: MemNote, name: string): string {
  if (n.kind === "nothing_idle") return pauseCopy.notifyNothingIdle;
  return pauseCopy.notifyWouldPause(clipName(name), formatIdle(n.idleSecs), formatBytes(n.anonBytes));
}
