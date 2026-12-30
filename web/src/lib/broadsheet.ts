// The Front page's ranking and its issue line (lib/frontpage.ts composes the
// page). Client-side and LLM-free: no in-daemon LLM, no endpoint of its own.
//
// Side-effect-free: no fetches, no Date.now() calls without an injectable
// `now`/`nowMs` parameter (tests pin exact timestamps).

import type { DocSummary } from "../api/client";

// ── 1. lead/feature scoring ────────────────────────────────────────────────

const RECENCY_HALF_LIFE_DAYS = 30;
const MAX_COMMENT_BONUS = 4;
const DAY_MS = 86_400_000;

/// Exponential half-life decay on an artifact's `mtime_unix` (unix seconds).
/// `nowMs` is the caller's clock (ms, `Date.now()`-shaped so callers never
/// have to remember a seconds/ms split at the call site). Missing mtime ⇒ 0
/// (can't score recency — the caller breaks ties on id, so this never
/// produces a random ordering). A
/// future mtime (clock skew) clamps to age 0 (decay 1), never > 1.
export function recencyDecay(
  mtimeUnix: number | null | undefined,
  nowMs: number,
): number {
  if (mtimeUnix == null) return 0;
  const ageDays = Math.max(0, (nowMs - mtimeUnix * 1000) / DAY_MS);
  return Math.pow(0.5, ageDays / RECENCY_HALF_LIFE_DAYS);
}

/// The decomposed lead/feature score: `wordFactor × recencyFactor ×
/// commentFactor`. Every factor is retained (not just the product) so the
/// UI can render a `ScoreExplain` chip (components/ScoreExplain.tsx) — the
/// house explainability move already used by the resurface strip.
export type ScoreExplain = {
  wordFactor: number;
  recencyFactor: number;
  commentFactor: number;
  openComments: number;
  score: number;
};

/// `ln(1 + word_count) × recency_decay(mtime, 30d half-life) × (1 +
/// min(open_comments, 4)/4)`. Missing `word_count` counts as 0 (a
/// zero-word article scores 0 — it still sorts, just last, via the
/// caller's deterministic id tiebreak).
export function scoreDoc(
  doc: DocSummary,
  openComments: number,
  nowMs: number,
): ScoreExplain {
  const wordFactor = Math.log(1 + Math.max(0, doc.word_count ?? 0));
  const recencyFactor = recencyDecay(doc.mtime_unix, nowMs);
  const commentFactor = 1 + Math.min(openComments, MAX_COMMENT_BONUS) / MAX_COMMENT_BONUS;
  return {
    wordFactor,
    recencyFactor,
    commentFactor,
    openComments,
    score: wordFactor * recencyFactor * commentFactor,
  };
}

// ── 2. masthead — "Vol. YYYY · No. WW" ─────────────────────────────────────

/// ISO-8601 week number + ISO week-year for a LOCAL calendar date (mirrors
/// `lib/time.ts`'s `dayBucket` — local-tz, not UTC — so "this week" agrees
/// with the reader's wall clock). Thursday-anchored: shift to the Thursday
/// of the same ISO week, then count from that ISO year's January 1st. A
/// year-end/year-start date can therefore belong to the OTHER calendar
/// year's ISO week 1 or 52/53 — the golden tests below pin the classic
/// boundary cases (2015/2016, 2020/2021, 2025/2026/2027).
export function isoWeekInfo(d: Date): { isoYear: number; week: number } {
  const date = new Date(d.getFullYear(), d.getMonth(), d.getDate());
  const isoDayNum = date.getDay() || 7; // Mon=1 .. Sun=7
  date.setDate(date.getDate() + 4 - isoDayNum); // Thursday of this ISO week
  const isoYear = date.getFullYear();
  const yearStart = new Date(isoYear, 0, 1);
  const diffDays = Math.round((date.getTime() - yearStart.getTime()) / DAY_MS);
  const week = Math.ceil((diffDays + 1) / 7);
  return { isoYear, week };
}

/// "Vol. 2026 · No. 03" — the masthead's issue line. Week is always
/// zero-padded to 2 digits (weeks run 1..53).
export function mastheadVolume(nowMs: number = Date.now()): string {
  const { isoYear, week } = isoWeekInfo(new Date(nowMs));
  return `Vol. ${isoYear} · No. ${String(week).padStart(2, "0")}`;
}
