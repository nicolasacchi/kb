// How much of a plan is used, as words. Pure: the clock is the caller's (unix seconds) and every
// figure comes from `GET /api/usage-limits`. Shown, never scored: nothing here orders the agents or
// picks one. A window whose reset time has passed says nothing about the one that began then, so it
// is not shown.

import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import type { UsagePlan } from "../../api/generated/UsagePlan";
import type { UsageWindow } from "../../api/generated/UsageWindow";
import type { StatusChip } from "../statusChips";

/** From here on a window is "nearly full", in percent. */
export const NEARLY_FULL_PCT = 80;
/** A figure older than this says its time wherever it is shown, in seconds. */
export const OLD_AFTER_SECS = 30 * 60;

export type LimitLevel = "ok" | "nearly" | "used-up";

/** The names people know the plans by. A provider that is not here keeps omp's id. */
const PLAN_NAMES: Readonly<Record<string, string>> = {
  anthropic: "Claude",
  "openai-codex": "Codex",
  "xai-oauth": "Grok",
  "github-copilot": "Copilot",
  "google-antigravity": "Antigravity",
  "google-gemini-cli": "Gemini",
  cursor: "Cursor",
};

export function providerName(provider: string): string {
  const known = Object.prototype.hasOwnProperty.call(PLAN_NAMES, provider);
  return known ? PLAN_NAMES[provider] : provider;
}

export function planName(plan: UsagePlan): string {
  const name = providerName(plan.provider);
  return plan.account === null ? name : `${name} (${plan.account})`;
}

export function levelOf(w: UsageWindow): LimitLevel {
  if (w.status === "exhausted") return "used-up";
  return w.used_pct !== null && w.used_pct >= NEARLY_FULL_PCT ? "nearly" : "ok";
}

/** The state in words: what the bar, the mark and the colour only repeat. */
export function usedWords(w: UsageWindow): string {
  const level = levelOf(w);
  if (level === "used-up") return "used up";
  if (w.used_pct === null) return "not used up";
  return level === "nearly" ? `${w.used_pct}% used, nearly full` : `${w.used_pct}% used`;
}

export function liveWindows(plan: UsagePlan, now: number): UsageWindow[] {
  return plan.windows.filter((w) => w.resets_at === null || w.resets_at > now);
}

/**
 * The window that says most about a plan: a used-up one, else the fullest; of two alike, the one
 * that resets last. An allowance of one model family stands for the plan only when the plan has
 * nothing else, and never under `shared`, where it would be a guess about the model in use.
 */
export function leadingWindow(plan: UsagePlan, now: number, shared = false): UsageWindow | null {
  const live = liveWindows(plan, now);
  const whole = live.filter((w) => w.shared);
  const rank = (w: UsageWindow): number => (w.status === "exhausted" ? 101 : (w.used_pct ?? -1));
  let best: UsageWindow | null = null;
  for (const w of whole.length > 0 || shared ? whole : live) {
    const more: number = best === null ? 1 : rank(w) - rank(best);
    if (best === null || more > 0 || (more === 0 && (w.resets_at ?? 0) > (best.resets_at ?? 0))) best = w;
  }
  return best;
}

export const clock = (d: Date): string => d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
const day = (d: Date): string => d.toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short" });
const sameDay = (a: Date, b: Date): boolean => a.toDateString() === b.toDateString();

/** "resets in 2 h 10 min", or the day when it is a day or more away. */
export function resetWords(w: UsageWindow, now: number): string | null {
  if (w.resets_at === null) return null;
  const mins = Math.floor((w.resets_at - now) / 60);
  if (mins < 1) return "resets in less than a minute";
  if (mins < 60) return `resets in ${mins} min`;
  const h = Math.floor(mins / 60);
  if (h >= 24) return `resets on ${day(new Date(w.resets_at * 1000))}`;
  return mins % 60 === 0 ? `resets in ${h} h` : `resets in ${h} h ${mins % 60} min`;
}

/** The same as a time of day, for a place that is not drawn again every minute. */
function resetTime(w: UsageWindow, now: number): string {
  if (w.resets_at === null) return "";
  const at = new Date(w.resets_at * 1000);
  return sameDay(at, new Date(now * 1000)) ? `, resets at ${clock(at)}` : `, resets on ${day(at)} at ${clock(at)}`;
}

/** "as of 10:42", with the day when that was not today. */
export function asOfWords(w: UsageWindow, now: number): string {
  const at = new Date(w.fetched_at * 1000);
  return sameDay(at, new Date(now * 1000)) ? `as of ${clock(at)}` : `as of ${day(at)}, ${clock(at)}`;
}

export const isOld = (w: UsageWindow, now: number): boolean => now - w.fetched_at > OLD_AFTER_SECS;

/** The harness that reported a figure about its own login. */
const REPORTER: Readonly<Record<UsageWindow["source"], string | null>> = { "claude-code": "claude", omp: null };

/**
 * The plan `harness` runs on, or null when that is not known for sure: of several accounts of one
 * provider, only the one the harness itself reported is known to be its own.
 */
export function planOf(reply: UsageLimitsReply, harness: string, provider: string): UsagePlan | null {
  const plans = reply.plans.filter((p) => p.provider === provider);
  if (plans.length === 1) return plans[0] ?? null;
  return plans.find((p) => p.windows.some((w) => REPORTER[w.source] === harness)) ?? null;
}

/** The terminal header's chip: nothing while there is room, then a warning, then a sentence with the time. */
export function limitChip(plan: UsagePlan, now: number): StatusChip | null {
  const w = leadingWindow(plan, now, true);
  if (w === null) return null;
  const level = levelOf(w);
  if (level === "ok") return null;
  const name = planName(plan);
  return {
    id: "limit",
    level,
    label: level === "used-up" ? `${name} limit used up${resetTime(w, now)}` : `${name} limit ${w.used_pct}%`,
    title: `${w.label}: ${usedWords(w)}${resetTime(w, now)}, ${asOfWords(w, now)}`,
  };
}

/** `chips` with the limit in front, where a narrow bar drops it last; only "Not saved" is more urgent. */
export function withLimitChip(chips: StatusChip[], limit: StatusChip | null): StatusChip[] {
  if (limit === null) return chips;
  const at = chips.findIndex((c) => c.id === "save") + 1;
  return [...chips.slice(0, at), limit, ...chips.slice(at)];
}

/** Why omp's figures are missing, in words. */
export const REASON_WORDS: Readonly<Record<NonNullable<UsageLimitsReply["reason"]>, string>> = {
  off: "Reading them is switched off on the host.",
  "not-installed": "omp reads them, and it is not installed on the host.",
  "timed-out": "omp did not answer in time.",
  failed: "omp could not read them.",
  unreadable: "omp gave an answer kb cannot read. It may be too old.",
  "runner-too-old": "The terminal runner is too old for this. Update kb-termd.",
  "runner-unreachable": "The terminal runner does not answer.",
};

/** Whether there is anything to say: not on an older daemon, and not where the operator switched it off. */
export function hasSomething(reply: UsageLimitsReply | null): reply is UsageLimitsReply {
  return reply !== null && (reply.plans.length > 0 || reply.reason !== "off");
}
