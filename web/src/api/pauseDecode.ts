// BPH-S3 — the total edge decoders for the pause wire (rows' `ended`/`pausing`/`memory` facts and
// `GET /api/terms/memory`). Imports only `decode.ts` and generated types, so `terms.ts` can use it
// without an import cycle. A field of the wrong type reads as "not reported"; an enum this build
// does not know reads as its `unknown` member; nothing here throws. Nested optional facts are `null`
// (the daemon's ts-rs types carry explicit nulls); an unknown byte count is null, never 0.

import { isRecord, num, oneOf, str } from "./decode";
import type { TermDeathMemory } from "./generated/TermDeathMemory";
import type { TermEndReason } from "./generated/TermEndReason";
import type { TermEnded } from "./generated/TermEnded";
import type { TermEndedBy } from "./generated/TermEndedBy";
import type { TermMemoryFacts } from "./generated/TermMemoryFacts";
import type { TermMemoryState } from "./generated/TermMemoryState";
import type { TermAtRisk } from "./generated/TermAtRisk";
import type { TermHostLoad } from "./generated/TermHostLoad";
import type { TermLoad } from "./generated/TermLoad";
import type { TermLoadKind } from "./generated/TermLoadKind";
import type { TermLoadOther } from "./generated/TermLoadOther";
import type { TermMemoryView } from "./generated/TermMemoryView";
import type { TermNearLimit } from "./generated/TermNearLimit";
import type { TermPauseAct } from "./generated/TermPauseAct";
import type { TermPauseCandidate } from "./generated/TermPauseCandidate";
import type { TermPausePhase } from "./generated/TermPausePhase";
import type { TermPauseVeto } from "./generated/TermPauseVeto";
import type { TermPausing } from "./generated/TermPausing";
import type { TermResume } from "./generated/TermResume";
import type { TermResumeUnavailable } from "./generated/TermResumeUnavailable";

const END_REASONS: readonly TermEndReason[] = ["exited", "paused_memory", "paused_manual", "oom_kill", "signal", "failed", "host_restart", "unknown"];
const ENDED_BY: readonly TermEndedBy[] = ["policy", "operator", "host", "self_exit", "unknown"];
const UNAVAILABLE: readonly TermResumeUnavailable[] = [
  "no_sid",
  "harness_unsupported",
  "cwd_missing",
  "sid_unverified",
  "record_lost",
  "already_open",
  "unknown",
];
const PHASES: readonly TermPausePhase[] = ["planned", "pausing", "unknown"];
const STATES: readonly TermMemoryState[] = ["calm", "rising", "tight"];
const LOAD_KINDS: readonly TermLoadKind[] = ["container", "service", "own"];
const VETOES: readonly TermPauseVeto[] = [
  "shell",
  "keep_running",
  "already_paused",
  "not_observed",
  "working",
  "blocked",
  "needs_count",
  "background_running",
  "dispatch_in_flight",
  "draft_queued",
  "viewed",
  "recently_active",
  "not_saved",
  "too_new",
  "recently_resumed",
  "recently_refused",
  "no_resume",
  "small_gain",
  "unknown",
];

/** The three wire words of `mode`; anything else reads as `off` (nothing is ever paused on a guess). */
export function decodeMode(v: unknown): "off" | "dry_run" | "on" {
  return v === "on" || v === "dry_run" ? v : "off";
}

function nonNeg(v: unknown): number | null {
  const n = num(v);
  return n !== null && n >= 0 ? n : null;
}

function bool(v: unknown): boolean | null {
  return typeof v === "boolean" ? v : null;
}

function decodeResume(raw: unknown): TermResume {
  const r = isRecord(raw) ? raw : {};
  // Resume is only ever offered when the wire says so; a missing field is "not available", never "available".
  const why = r.unavailable === undefined || r.unavailable === null ? null : (oneOf(r.unavailable, UNAVAILABLE) ?? "unknown");
  const sid = str(r.resume_sid);
  return {
    available: r.available === true,
    unavailable: why,
    harness: str(r.harness) ?? "",
    cwd: str(r.cwd),
    renderer: str(r.renderer),
    resume_sid: sid !== null && sid !== "" ? sid : null,
  };
}

function decodeDeathMemory(raw: unknown): TermDeathMemory | null {
  if (!isRecord(raw)) return null;
  return { peak_bytes: nonNeg(raw.peak_bytes), anon_bytes: nonNeg(raw.anon_bytes), swap_bytes: nonNeg(raw.swap_bytes) };
}

/** The `ended` fact of a terminal row, or null when the row carries none (or a non-object). */
export function decodeEnded(raw: unknown): TermEnded | null {
  if (!isRecord(raw)) return null;
  return {
    reason: oneOf(raw.reason, END_REASONS) ?? "unknown",
    by: oneOf(raw.by, ENDED_BY) ?? "unknown",
    at_unix: nonNeg(raw.at_unix) ?? 0,
    exit_status: num(raw.exit_status),
    forced: bool(raw.forced),
    memory: decodeDeathMemory(raw.memory),
    freed_bytes_est: nonNeg(raw.freed_bytes_est),
    idle_secs: nonNeg(raw.idle_secs),
    capture_flushed: bool(raw.capture_flushed),
    dirty_cwd: bool(raw.dirty_cwd),
    resume: decodeResume(raw.resume),
  };
}

/** The pause fact of a live row (planned warn window, or in flight), or null. */
export function decodePausing(raw: unknown): TermPausing | null {
  if (!isRecord(raw)) return null;
  const deadline = nonNeg(raw.deadline_unix);
  if (deadline === null) return null;
  return {
    phase: oneOf(raw.phase, PHASES) ?? "unknown",
    deadline_unix: deadline,
    by: oneOf(raw.by, ENDED_BY) ?? "unknown",
  };
}

/** Memory facts of a live row; null when it is not an object or reports no current size. */
export function decodeMemoryFacts(raw: unknown): TermMemoryFacts | null {
  if (!isRecord(raw)) return null;
  const current = nonNeg(raw.current_bytes);
  if (current === null) return null;
  return {
    current_bytes: current,
    anon_bytes: nonNeg(raw.anon_bytes),
    swap_bytes: nonNeg(raw.swap_bytes),
    peak_bytes: nonNeg(raw.peak_bytes),
    shmem_bytes: nonNeg(raw.shmem_bytes),
  };
}

function decodeCandidate(raw: unknown): TermPauseCandidate | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  if (id === null || id === "") return null;
  const eligible = raw.eligible === true;
  return {
    id,
    harness: str(raw.harness) ?? "",
    idle_secs: nonNeg(raw.idle_secs) ?? 0,
    anon_bytes: nonNeg(raw.anon_bytes) ?? 0,
    eligible,
    // An ineligible candidate with a missing or foreign veto word reads as `unknown`, never as eligible.
    veto: eligible ? null : (oneOf(raw.veto, VETOES) ?? "unknown"),
  };
}

const id = (raw: Record<string, unknown>): string | null => str(raw.id) || null;

function decodeAtRisk(raw: unknown): TermAtRisk | null {
  if (!isRecord(raw)) return null;
  const [term, bytes] = [id(raw), nonNeg(raw.bytes)];
  return term === null || bytes === null ? null : { id: term, bytes };
}

function decodeNearLimit(raw: unknown): TermNearLimit | null {
  const risk = decodeAtRisk(raw);
  const limit = isRecord(raw) ? nonNeg(raw.limit_bytes) : null;
  return risk === null || limit === null ? null : { ...risk, limit_bytes: limit };
}

const rates = (raw: Record<string, unknown>): Pick<TermLoad, "cpu_cores" | "read_bps" | "write_bps"> => ({
  cpu_cores: nonNeg(raw.cpu_cores),
  read_bps: nonNeg(raw.read_bps),
  write_bps: nonNeg(raw.write_bps),
});

function decodeTermLoad(raw: unknown): TermLoad | null {
  if (!isRecord(raw)) return null;
  const term = id(raw);
  return term === null ? null : { id: term, ...rates(raw), io_full_avg10: nonNeg(raw.io_full_avg10) };
}

function decodeOther(raw: unknown): TermLoadOther | null {
  if (!isRecord(raw)) return null;
  const kind = oneOf(raw.kind, LOAD_KINDS);
  return kind === null ? null : { kind, name: str(raw.name) ?? "", ...rates(raw) };
}

/** How loaded the machine is; null when the daemon does not say (an older one, or an older runner). */
function decodeHostLoad(raw: unknown): TermHostLoad | null {
  if (!isRecord(raw)) return null;
  return {
    cpu_avg10: nonNeg(raw.cpu_avg10),
    io_avg10: nonNeg(raw.io_avg10),
    cpu_busy: raw.cpu_busy === true,
    io_busy: raw.io_busy === true,
    terms: decodeList(raw.terms, decodeTermLoad),
    others: decodeList(raw.others, decodeOther),
  };
}

function decodeAct(raw: unknown): TermPauseAct | null {
  if (!isRecord(raw)) return null;
  const term = str(raw.term);
  if (term === null || term === "") return null;
  return {
    at_unix: nonNeg(raw.at_unix) ?? 0,
    term,
    kind: str(raw.kind) ?? "",
    by: oneOf(raw.by, ENDED_BY) ?? "unknown",
    idle_secs: nonNeg(raw.idle_secs),
    freed_bytes_est: nonNeg(raw.freed_bytes_est),
  };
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

/** `GET /api/terms/memory` decoded; null when the body is not an object or its state word is unknown. A null reading stays null. */
export function decodeTermMemory(raw: unknown): TermMemoryView | null {
  if (!isRecord(raw)) return null;
  // A state word this build does not know is not drawn at all: it must never read as calm (which offers Resume all).
  const state = oneOf(raw.state, STATES);
  if (state === null) return null;
  const total = nonNeg(raw.mem_total_bytes);
  const risk = decodeAtRisk(raw.at_risk);
  const near = decodeList(raw.near_limit, decodeNearLimit);
  const load = decodeHostLoad(raw.load);
  return {
    mode: decodeMode(raw.mode),
    // An older daemon does not send it: the setting's default is on.
    notify: raw.notify !== false,
    state,
    brake: raw.brake === true,
    nothing_idle: raw.nothing_idle === true,
    psi_full_avg10: nonNeg(raw.psi_full_avg10),
    swap_pct: nonNeg(raw.swap_pct),
    mem_available_bytes: nonNeg(raw.mem_available_bytes),
    mem_total_bytes: total !== null && total > 0 ? total : null,
    sessions: nonNeg(raw.sessions) ?? 0,
    candidates: decodeList(raw.candidates, decodeCandidate),
    last_acts: decodeList(raw.last_acts, decodeAct),
    would_pause_7d: nonNeg(raw.would_pause_7d) ?? 0,
    ...(risk === null ? {} : { at_risk: risk }),
    ...(near.length === 0 ? {} : { near_limit: near }),
    ...(load === null ? {} : { load }),
  };
}
