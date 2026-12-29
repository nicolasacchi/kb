// BPH-S3 — the SPA client for "Pause to free memory" (the edge decoders live in `pauseDecode.ts`).
//
// Wire shapes are the daemon's generated types (`./generated/Term*`, ts-rs, from `kb_core::terminal_pause::wire`). Reads go through the total
// decoders, so a hostile body never throws (the 2026-12-22 blank page came from one stale row).
//
// Routes (design section 11), all terminal tier: same-origin, intent header, no token, never a
// loopback bypass. No new export in this file is an `export type|interface` (the wire ratchet
// counts those in `web/src/api/*.ts`); the types live in `./generated`.

import { currentDaemonBase } from "./base";
import { isRecord, oneOf, str } from "./decode";
import { decodeTermMemory } from "./pauseDecode";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "./terms";
import type { Look } from "../terminal/toldLook";
import type { TermResumeUnavailable } from "./generated/TermResumeUnavailable";
import type { TermMemoryView } from "./generated/TermMemoryView";

const UNAVAILABLE: readonly TermResumeUnavailable[] = [
  "no_sid",
  "harness_unsupported",
  "cwd_missing",
  "sid_unverified",
  "record_lost",
  "already_open",
  "unknown",
];

const JSON_HEADERS: Record<string, string> = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

/**
 * `GET /api/terms/memory` (the pressure strip and the "Next to pause" queue). A 404 means this
 * daemon has no pause feature (older build): resolves to null so the strip simply is not drawn.
 */
export async function fetchTermMemory(signal?: AbortSignal): Promise<TermMemoryView | null> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/memory`, { headers: JSON_HEADERS, signal });
  if (res.status === 404) return null;
  if (!res.ok) throw await termsError(res);
  return decodeTermMemory(await res.json());
}

/** The problem type of a pause refused because the session is working and the request did not confirm. */
export const CONFIRM_WORKING_TYPE = "urn:kb:errors:confirm-working";
/** The problem type of a pause refused because the session is not saved and the request did not confirm. */
export const CONFIRM_UNSAVED_TYPE = "urn:kb:errors:confirm-unsaved";
/** The problem type of a pause or resume the terminal runner is too old to carry out. */
export const RUNNER_TOO_OLD_TYPE = "urn:kb:errors:runner-too-old";

/**
 * `POST /api/terms/{id}/pause` (a manual pause): 202 `{id, phase, deadline_unix}`. `confirmed` is what the operator
 * confirmed; a working session without `working` answers 409 `confirm-working`, one that is not saved without
 * `unsaved` 409 `confirm-unsaved` (`TermsApiError`s of those types), nothing planned.
 */
export async function pauseTerm(termId: string, confirmed: { working?: boolean; unsaved?: boolean }, signal?: AbortSignal): Promise<"planned" | "pausing"> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/pause`, {
    method: "POST",
    headers: { ...JSON_HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify({
      ...(confirmed.working === true ? { confirm_working: true } : {}),
      ...(confirmed.unsaved === true ? { confirm_unsaved: true } : {}),
    }),
    signal,
  });
  if (!res.ok) throw await termsError(res);
  let phase: unknown = null;
  try {
    const body: unknown = await res.json();
    phase = isRecord(body) ? body.phase : null;
  } catch {
    // an unreadable 2xx body is still an accepted pause
  }
  return phase === "planned" ? "planned" : "pausing";
}

/** `PUT|DELETE /api/terms/{id}/keep`: pin (or unpin) a terminal against automatic pausing. 204. */
export async function setKeepRunning(termId: string, keep: boolean, signal?: AbortSignal): Promise<void> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/keep`, {
    method: keep ? "PUT" : "DELETE",
    headers: JSON_HEADERS,
    signal,
  });
  if (!res.ok) throw await termsError(res);
}

/** A refused `resume`: the typed reason the card names. */
export class ResumeError extends Error {
  readonly status: number;
  /** `cwd_missing` (409 `resume-cwd-missing`), a typed `unavailable` reason, or `other`. */
  readonly kind: "cwd_missing" | "unavailable" | "runner_too_old" | "other";
  readonly reason: TermResumeUnavailable | null;
  constructor(status: number, kind: "cwd_missing" | "unavailable" | "runner_too_old" | "other", reason: TermResumeUnavailable | null, message: string) {
    super(message);
    this.name = "ResumeError";
    this.status = status;
    this.kind = kind;
    this.reason = reason;
  }
}

/** True for the 409 a pause answers when the session is working and the request did not confirm. */
export const isConfirmWorking = (e: unknown): boolean => e instanceof TermsApiError && e.type === CONFIRM_WORKING_TYPE;
export const isConfirmUnsaved = (e: unknown): boolean => e instanceof TermsApiError && e.type === CONFIRM_UNSAVED_TYPE;
/** True for the 409 that says the terminal runner predates the operation. */
export const isRunnerTooOld = (e: unknown): boolean => e instanceof TermsApiError && e.type === RUNNER_TOO_OLD_TYPE;

function problemTail(v: unknown): string {
  if (typeof v !== "string") return "";
  const i = v.lastIndexOf(":");
  return i >= 0 ? v.slice(i + 1) : v;
}

/** Pure: a problem+json body (any shape) as the typed resume error. */
export function resumeErrorFrom(status: number, body: unknown, statusText: string): ResumeError {
  const p = isRecord(body) ? body : {};
  const tag = problemTail(p.type) || (typeof p.code === "string" ? p.code : "");
  const detail = str(p.detail) ?? str(p.title) ?? `${status} ${statusText}`;
  if (tag === "runner-too-old") return new ResumeError(status, "runner_too_old", null, detail);
  if (tag === "resume-cwd-missing") return new ResumeError(status, "cwd_missing", "cwd_missing", detail);
  if (tag === "resume-unavailable") {
    return new ResumeError(status, "unavailable", oneOf(p.reason, UNAVAILABLE) ?? "unknown", detail);
  }
  return new ResumeError(status, "other", null, detail);
}

/**
 * `POST /api/terms/{id}/resume`: idempotent (an already-resumed id answers 200 with the live row), the SAME id
 * and URL. `advisory` is the daemon's `memory-tight` note, when it sent one. `look` is how this page shows it; without
 * one it comes back with the look it had.
 */
export async function resumeTerm(termId: string, look?: { look: Look; own_theme?: true } | null, signal?: AbortSignal): Promise<{ advisory: string | null }> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/resume`, {
    method: "POST",
    headers: { ...JSON_HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify(look ?? {}),
    signal,
  });
  if (!res.ok) {
    let body: unknown = null;
    try {
      body = await res.json();
    } catch {
      // bodiless: the status line is the message
    }
    throw resumeErrorFrom(res.status, body, res.statusText);
  }
  let advisory: string | null = null;
  try {
    const body: unknown = await res.json();
    advisory = isRecord(body) ? str(body.advisory) : null;
  } catch {
    // an unreadable 2xx body is still a resumed terminal
  }
  return { advisory };
}
