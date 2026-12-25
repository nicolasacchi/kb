// When a session's context is almost full: one notice per climb over the limit. Pure but for the stored choice.
//
// The number is the harness's own (`status.context_pct`), so a session that reports none is never named. What is
// over the limit when the page opens is a baseline, not news: the bars show it. A session is named again only
// after its context fell REARM_GAP below the limit, which is what a compaction or a new conversation does.

import type { StorageLike } from "../hub/termPrefs";

export const CONTEXT_LIMITS = [70, 80, 90] as const;
export type ContextLimit = (typeof CONTEXT_LIMITS)[number] | "off";
export const CONTEXT_LIMIT_DEFAULT: ContextLimit = 80;
export const CONTEXT_LIMIT_KEY = "kb-term-context-notice";
export const REARM_GAP = 10;

export interface ContextReading {
  readonly sid: string;
  readonly termId: string;
  readonly title: string;
  readonly project: string;
  /** Null: not reported now. It neither names the session nor lets it be named again. */
  readonly pct: number | null;
}

/** `told`: the sessions named already; null before the first reading. */
export function contextStep(
  told: ReadonlySet<string> | null,
  rows: readonly ContextReading[],
  limit: ContextLimit,
): { told: ReadonlySet<string>; full: ContextReading[] } {
  const next = new Set(told ?? []);
  const full: ContextReading[] = [];
  for (const r of rows) {
    if (r.pct === null) continue;
    if (limit !== "off" && r.pct >= limit) {
      if (!next.has(r.sid) && told !== null) full.push(r);
      next.add(r.sid);
    } else if (limit === "off" || r.pct < limit - REARM_GAP) {
      next.delete(r.sid);
    }
  }
  return { told: next, full };
}

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function getContextLimit(store: StorageLike | null = defaultStore()): ContextLimit {
  try {
    const raw = store?.getItem(CONTEXT_LIMIT_KEY) ?? null;
    if (raw === "off") return "off";
    return CONTEXT_LIMITS.find((n) => String(n) === raw) ?? CONTEXT_LIMIT_DEFAULT;
  } catch {
    return CONTEXT_LIMIT_DEFAULT;
  }
}

export function setContextLimit(limit: ContextLimit, store: StorageLike | null = defaultStore()): void {
  try {
    if (limit === CONTEXT_LIMIT_DEFAULT) store?.removeItem(CONTEXT_LIMIT_KEY);
    else store?.setItem(CONTEXT_LIMIT_KEY, String(limit));
  } catch {
    // Quota or private mode: the choice lasts as long as the page.
  }
}
