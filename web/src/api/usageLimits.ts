// The SPA client of `GET /api/usage-limits` (terminal tier): how much of each plan signed in on the
// host is used, and when it resets. The shapes are the daemon's generated types; the decoder is
// total, so a body of another daemon version never throws.

import { currentDaemonBase } from "./base";
import { decodeRows, isRecord, num, oneOf, str } from "./decode";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "./terms";
import type { UsageLimitsReply } from "./generated/UsageLimitsReply";
import type { UsagePlan } from "./generated/UsagePlan";
import type { UsageWindow } from "./generated/UsageWindow";

const REASONS: readonly NonNullable<UsageLimitsReply["reason"]>[] = [
  "off",
  "not-installed",
  "timed-out",
  "failed",
  "unreadable",
  "runner-too-old",
  "runner-unreachable",
];

function decodeWindow(raw: unknown): UsageWindow | null {
  if (!isRecord(raw)) return null;
  const window = str(raw.window);
  const status = oneOf(raw.status, ["ok", "exhausted"] as const);
  const fetched_at = num(raw.fetched_at);
  if (window === null || status === null || fetched_at === null) return null;
  const pct = num(raw.used_pct);
  return {
    window,
    label: str(raw.label) ?? window,
    shared: raw.shared === true,
    used_pct: pct !== null && pct >= 0 && pct <= 100 ? pct : null,
    resets_at: num(raw.resets_at),
    fetched_at,
    source: oneOf(raw.source, ["omp", "claude-code"] as const) ?? "omp",
    status,
  };
}

function decodePlan(raw: unknown): UsagePlan | null {
  if (!isRecord(raw)) return null;
  const provider = str(raw.provider);
  const windows = decodeRows(raw.windows, decodeWindow).ok;
  return provider === null || windows.length === 0 ? null : { provider, account: str(raw.account), windows };
}

/** The reply decoded; null when the body is not one. */
export function decodeUsageLimits(raw: unknown): UsageLimitsReply | null {
  if (!isRecord(raw) || !Array.isArray(raw.plans)) return null;
  const none = raw.reason === null || raw.reason === undefined;
  return {
    checked_at: num(raw.checked_at),
    // A reason this build has no words for is still a reason.
    reason: none ? null : (oneOf(raw.reason, REASONS) ?? "failed"),
    plans: decodeRows(raw.plans, decodePlan).ok,
  };
}

/** Null when this daemon has no such route (an older build, or the terminal tier is off). */
export async function fetchUsageLimits(signal?: AbortSignal): Promise<UsageLimitsReply | null> {
  const res = await fetch(`${currentDaemonBase()}/api/usage-limits`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (res.status === 404) return null;
  if (!res.ok) throw await termsError(res);
  return decodeUsageLimits(await res.json());
}
