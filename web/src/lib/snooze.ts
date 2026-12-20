// SNOOZE - pure rules for snoozing a waiting or blocked session off the attention surfaces.
//
// Browser-local attention state: nothing here reaches the daemon and no ranking module reads it (a source scan
// pins that). The daemon's request fingerprint is not on the wire, so the client derives its own baseline from
// what the row does carry; any change of that baseline wakes the session regardless of the timer.

import type { LiveStatusRow } from "../api/sessions";
import { rowRequest } from "./liveRowWire";

export type SnoozeWake = "time" | "change";

export type SnoozeEntry = {
  sid: string;
  /** Unix ms of the deadline; null for a change-only snooze (capped by SNOOZE_CHANGE_CAP_MS). */
  until: number | null;
  wake: SnoozeWake;
  /** `snoozeBaseline` of the row when it was snoozed. */
  baseline: string;
  /** Unix ms the snooze was set. */
  at: number;
};

export type SnoozePreset = "15m" | "1h" | "tomorrow" | "change";

export const SNOOZE_PRESETS: readonly { id: SnoozePreset; label: string }[] = [
  { id: "15m", label: "15 minutes" },
  { id: "1h", label: "1 hour" },
  { id: "tomorrow", label: "Until tomorrow morning" },
  { id: "change", label: "Until it changes" },
];

/** A change-only snooze never outlives this. */
export const SNOOZE_CHANGE_CAP_MS = 7 * 24 * 60 * 60 * 1000;

export const MORNING_HOUR = 8;

const SID_RE = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;

export function isSnoozeSid(s: unknown): s is string {
  return typeof s === "string" && SID_RE.test(s);
}

/**
 * Only a session that waits on the operator can be snoozed: a blocked row, or `waiting`/`cold`. Working,
 * finished and presumed-ended rows have nothing to quiet.
 */
export function canSnooze(row: Pick<LiveStatusRow, "state" | "blocked">): boolean {
  if (row.state === "finished" || row.state === "presumed_ended") return false;
  return row.blocked === true || row.state === "waiting" || row.state === "cold";
}

/**
 * The client's own view fingerprint: state class, blocked flag, the pending request's fields and the instant the
 * block was raised. Silence escalation (`cold` after `waiting`, `stalled` after `working`) is the same holder on
 * the same axis, so it never changes the baseline.
 */
export function snoozeBaseline(row: LiveStatusRow): string {
  const state = row.state === "cold" ? "waiting" : row.state === "stalled" ? "working" : row.state;
  const request = JSON.stringify([rowRequest(row) ?? null, row.blocked_since_unix ?? null]);
  return JSON.stringify([state, row.blocked === true, request]);
}

/** The instant a snooze stops applying on its own. */
export function snoozeDeadline(e: Pick<SnoozeEntry, "until" | "at">): number {
  return e.until ?? e.at + SNOOZE_CHANGE_CAP_MS;
}

/** True while the entry still quiets this row: before the deadline AND the row's view is the one snoozed. */
export function isSnoozed(entry: SnoozeEntry, row: LiveStatusRow | undefined, nowMs: number): boolean {
  if (row === undefined) return false;
  if (nowMs >= snoozeDeadline(entry)) return false;
  return snoozeBaseline(row) === entry.baseline;
}

/** The next 08:00 local strictly after `nowMs` (DST-safe: built from calendar fields). */
export function nextMorning(nowMs: number): number {
  const d = new Date(nowMs);
  const today = new Date(d.getFullYear(), d.getMonth(), d.getDate(), MORNING_HOUR);
  if (today.getTime() > nowMs) return today.getTime();
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1, MORNING_HOUR).getTime();
}

export function presetUntil(p: SnoozePreset, nowMs: number): number | null {
  switch (p) {
    case "15m":
      return nowMs + 15 * 60_000;
    case "1h":
      return nowMs + 60 * 60_000;
    case "tomorrow":
      return nextMorning(nowMs);
    case "change":
      return null;
  }
}

export function makeSnooze(row: LiveStatusRow, preset: SnoozePreset, nowMs: number): SnoozeEntry {
  const until = presetUntil(preset, nowMs);
  return {
    sid: row.session_id,
    until,
    wake: until === null ? "change" : "time",
    baseline: snoozeBaseline(row),
    at: nowMs,
  };
}

const pad = (n: number): string => String(n).padStart(2, "0");

/** `snoozed until 14:30`, `snoozed until tomorrow 08:00`, or `snoozed until it changes`. */
export function snoozeLabel(e: SnoozeEntry, nowMs: number): string {
  if (e.until === null) return "snoozed until it changes";
  const u = new Date(e.until);
  const n = new Date(nowMs);
  const hm = `${pad(u.getHours())}:${pad(u.getMinutes())}`;
  const dayDiff = Math.round(
    (new Date(u.getFullYear(), u.getMonth(), u.getDate()).getTime() -
      new Date(n.getFullYear(), n.getMonth(), n.getDate()).getTime()) /
      86_400_000,
  );
  if (dayDiff <= 0) return `snoozed until ${hm}`;
  if (dayDiff === 1) return `snoozed until tomorrow ${hm}`;
  return `snoozed until ${u.getFullYear()}-${pad(u.getMonth() + 1)}-${pad(u.getDate())} ${hm}`;
}

/** The active snoozes for a row set at `nowMs`: sid -> entry. */
export function activeSnoozes(
  entries: readonly SnoozeEntry[],
  rows: readonly LiveStatusRow[],
  nowMs: number,
): ReadonlyMap<string, SnoozeEntry> {
  const bySid = new Map(rows.map((r) => [r.session_id, r]));
  const out = new Map<string, SnoozeEntry>();
  for (const e of entries) {
    if (isSnoozed(e, bySid.get(e.sid), nowMs)) out.set(e.sid, e);
  }
  return out;
}
