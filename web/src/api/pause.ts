// BPH-S3 — the SPA client for "Pause to free memory" (the edge decoders live in `pauseDecode.ts`).
//
// Wire shapes are the generated types (`./generated/*`, ts-rs; hand-written exactly as ts-rs v12
// emits them until lane S2's export lands, then they must match it). Reads go through the total
// decoders, so a hostile body never throws (the 2026-12-22 blank page came from one stale row).
//
// Routes (design section 11), all terminal tier: same-origin, intent header, no token, never a
// loopback bypass. No new export in this file is an `export type|interface` (the wire ratchet
// counts those in `web/src/api/*.ts`); the types live in `./generated`.

import { currentDaemonBase } from "./base";
import { isRecord, oneOf, str } from "./decode";
import { decodeTermMemory } from "./pauseDecode";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "./terms";
import type { ResumeUnavailable } from "./generated/ResumeUnavailable";
import type { TermMemoryResponse } from "./generated/TermMemoryResponse";

const UNAVAILABLE: readonly ResumeUnavailable[] = [
  "no_sid",
  "harness_unsupported",
  "cwd_missing",
  "sid_unverified",
  "record_lost",
  "unknown",
];

const JSON_HEADERS: Record<string, string> = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

/**
 * `GET /api/terms/memory` (the pressure strip and the "Next to pause" queue). A 404 means this
 * daemon has no pause feature (older build): resolves to null so the strip simply is not drawn.
 */
export async function fetchTermMemory(signal?: AbortSignal): Promise<TermMemoryResponse | null> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/memory`, { headers: JSON_HEADERS, signal });
  if (res.status === 404) return null;
  if (!res.ok) throw await termsError(res);
  return decodeTermMemory(await res.json());
}

/** `POST /api/terms/{id}/pause` (a manual pause). `confirmWorking` is sent only after the operator confirmed. */
export async function pauseTerm(termId: string, confirmWorking: boolean, signal?: AbortSignal): Promise<"planned" | "pausing"> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/pause`, {
    method: "POST",
    headers: { ...JSON_HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify(confirmWorking ? { confirm_working: true } : {}),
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
  readonly kind: "cwd_missing" | "unavailable" | "other";
  readonly reason: ResumeUnavailable | null;
  constructor(status: number, kind: "cwd_missing" | "unavailable" | "other", reason: ResumeUnavailable | null, message: string) {
    super(message);
    this.name = "ResumeError";
    this.status = status;
    this.kind = kind;
    this.reason = reason;
  }
}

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
  if (tag === "resume-cwd-missing") return new ResumeError(status, "cwd_missing", "cwd_missing", detail);
  if (tag === "resume-unavailable") {
    return new ResumeError(status, "unavailable", oneOf(p.reason, UNAVAILABLE) ?? "unknown", detail);
  }
  return new ResumeError(status, "other", null, detail);
}

/**
 * `POST /api/terms/{id}/resume`: idempotent (an already-resumed id answers 200 with the live row), the SAME id
 * and URL. `advisory` is the daemon's `memory-tight` note, when it sent one.
 */
export async function resumeTerm(termId: string, signal?: AbortSignal): Promise<{ advisory: string | null }> {
  const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/resume`, {
    method: "POST",
    headers: { ...JSON_HEADERS, "Content-Type": "application/json" },
    body: "{}",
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
