// BPH-S3 — the total edge decoders for the pause wire (rows' `ended`/`pausing`/`memory` facts and
// `GET /api/terms/memory`). Imports only `decode.ts` and generated types, so `terms.ts` can use it
// without an import cycle. A field of the wrong type reads as "not reported"; an enum this build
// does not know reads as its `unknown` member; nothing here throws.

import { isRecord, num, oneOf, str } from "./decode";
import type { CandidateStatus } from "./generated/CandidateStatus";
import type { EndReason } from "./generated/EndReason";
import type { Ended } from "./generated/Ended";
import type { EndedBy } from "./generated/EndedBy";
import type { MemoryCandidate } from "./generated/MemoryCandidate";
import type { MemoryFacts } from "./generated/MemoryFacts";
import type { MemoryState } from "./generated/MemoryState";
import type { PauseAct } from "./generated/PauseAct";
import type { PauseMode } from "./generated/PauseMode";
import type { PauseOutcome } from "./generated/PauseOutcome";
import type { Pausing } from "./generated/Pausing";
import type { Resume } from "./generated/Resume";
import type { ResumeUnavailable } from "./generated/ResumeUnavailable";
import type { TermMemoryResponse } from "./generated/TermMemoryResponse";


const END_REASONS: readonly EndReason[] = ["exited", "paused_memory", "paused_manual", "oom_kill", "signal", "failed", "unknown"];
const ENDED_BY: readonly EndedBy[] = ["policy", "operator", "host", "self_exit", "unknown"];
const UNAVAILABLE: readonly ResumeUnavailable[] = [
  "no_sid",
  "harness_unsupported",
  "cwd_missing",
  "sid_unverified",
  "record_lost",
  "unknown",
];
const MODES: readonly PauseMode[] = ["off", "dry_run", "on"];
const STATES: readonly MemoryState[] = ["calm", "rising", "tight", "unknown"];
const STATUSES: readonly CandidateStatus[] = ["eligible", "keep_running", "busy", "waiting_for_you", "needs_count", "unknown"];
const OUTCOMES: readonly PauseOutcome[] = ["paused", "would_pause", "cancelled", "failed", "unknown"];

function nonNeg(v: unknown): number | undefined {
  const n = num(v);
  return n !== null && n >= 0 ? n : undefined;
}

function decodeResume(raw: unknown): Resume {
  const r = isRecord(raw) ? raw : {};
  const out: Resume = { available: r.available === true, harness: str(r.harness) ?? "", cwd: str(r.cwd) ?? "" };
  // Resume is only ever offered when the wire says so; a missing field is "not available", never "available".
  const why = r.unavailable === undefined || r.unavailable === null ? null : (oneOf(r.unavailable, UNAVAILABLE) ?? "unknown");
  if (why !== null) out.unavailable = why;
  const renderer = str(r.renderer);
  if (renderer !== null) out.renderer = renderer;
  const sid = str(r.resume_sid);
  if (sid !== null && sid !== "") out.resume_sid = sid;
  return out;
}

/** The `ended` fact of a terminal row, or null when the row carries none (or a non-object). */
export function decodeEnded(raw: unknown): Ended | null {
  if (!isRecord(raw)) return null;
  const out: Ended = {
    reason: oneOf(raw.reason, END_REASONS) ?? "unknown",
    by: oneOf(raw.by, ENDED_BY) ?? "unknown",
    at_unix: nonNeg(raw.at_unix) ?? 0,
    resume: decodeResume(raw.resume),
  };
  const status = num(raw.exit_status);
  if (status !== null) out.exit_status = status;
  if (typeof raw.forced === "boolean") out.forced = raw.forced;
  if (isRecord(raw.memory)) {
    out.memory = {
      peak_bytes: nonNeg(raw.memory.peak_bytes) ?? 0,
      anon_bytes: nonNeg(raw.memory.anon_bytes) ?? 0,
      swap_bytes: nonNeg(raw.memory.swap_bytes) ?? 0,
    };
  }
  const freed = nonNeg(raw.freed_bytes_est);
  if (freed !== undefined) out.freed_bytes_est = freed;
  const idle = nonNeg(raw.idle_secs);
  if (idle !== undefined) out.idle_secs = idle;
  if (typeof raw.capture_flushed === "boolean") out.capture_flushed = raw.capture_flushed;
  if (typeof raw.dirty_cwd === "boolean") out.dirty_cwd = raw.dirty_cwd;
  return out;
}

/** The warn-window fact of a live row, or null. */
export function decodePausing(raw: unknown): Pausing | null {
  if (!isRecord(raw)) return null;
  const deadline = nonNeg(raw.deadline_unix);
  if (deadline === undefined) return null;
  return { deadline_unix: deadline, by: oneOf(raw.by, ENDED_BY) ?? "unknown" };
}

/** Memory facts of a live row; null when it is not an object. */
export function decodeMemoryFacts(raw: unknown): MemoryFacts | null {
  if (!isRecord(raw)) return null;
  const f: MemoryFacts = {
    current_bytes: nonNeg(raw.current_bytes) ?? 0,
    anon_bytes: nonNeg(raw.anon_bytes) ?? 0,
    swap_bytes: nonNeg(raw.swap_bytes) ?? 0,
    peak_bytes: nonNeg(raw.peak_bytes) ?? 0,
    shmem_bytes: nonNeg(raw.shmem_bytes) ?? 0,
  };
  return f;
}

function decodeCandidate(raw: unknown): MemoryCandidate | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  if (id === null || id === "") return null;
  return {
    id,
    idle_secs: nonNeg(raw.idle_secs) ?? 0,
    anon_bytes: nonNeg(raw.anon_bytes) ?? 0,
    status: oneOf(raw.status, STATUSES) ?? "unknown",
  };
}

function decodeAct(raw: unknown): PauseAct | null {
  if (!isRecord(raw)) return null;
  const term = str(raw.term);
  if (term === null || term === "") return null;
  return { at_unix: nonNeg(raw.at_unix) ?? 0, term, outcome: oneOf(raw.outcome, OUTCOMES) ?? "unknown" };
}

function decodeList<T>(raw: unknown, one: (r: unknown) => T | null): T[] {
  if (!Array.isArray(raw)) return [];
  const out: T[] = [];
  for (const r of raw) {
    const v = one(r);
    if (v !== null) out.push(v);
  }
  return out;
}

/** `GET /api/terms/memory` decoded; null when the body is not an object at all. */
export function decodeTermMemory(raw: unknown): TermMemoryResponse | null {
  if (!isRecord(raw)) return null;
  const total = nonNeg(raw.mem_total_bytes);
  return {
    mode: oneOf(raw.mode, MODES) ?? "off",
    state: oneOf(raw.state, STATES) ?? "unknown",
    brake: raw.brake === true,
    nothing_idle: raw.nothing_idle === true,
    psi_full_avg10: nonNeg(raw.psi_full_avg10) ?? 0,
    swap_pct: nonNeg(raw.swap_pct) ?? 0,
    mem_available_bytes: nonNeg(raw.mem_available_bytes) ?? 0,
    ...(total !== undefined && total > 0 ? { mem_total_bytes: total } : {}),
    sessions: nonNeg(raw.sessions) ?? 0,
    candidates: decodeList(raw.candidates, decodeCandidate),
    last_acts: decodeList(raw.last_acts, decodeAct),
    would_pause_7d: nonNeg(raw.would_pause_7d) ?? 0,
  };
}

