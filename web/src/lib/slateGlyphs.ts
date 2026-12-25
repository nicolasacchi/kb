// The board's ONE glyph/colour map (design §10 "Glyphs and colour").
//
// PURE — no React, no DOM, no fetch. Two rules the vitest suite pins:
//
//   1. every kind AND every state has a glyph AND a WORD. Nothing on the
//      board is ever conveyed by shape or colour alone; the card renders
//      the word beside the glyph, and the glyph itself is always
//      `aria-hidden` with the word as its text alternative.
//      The glyph is a NAME in the shared drawn set (`@kb/ui/icons`), not an
//      emoji: a machine without an emoji font paints an empty box for one.
//   2. colour is a `tokens.css` custom property NAME, never a literal —
//      families per the design: status `--accent`, work `--blue`,
//      questions `--warn`, knowledge `--ok`, tried `--danger`,
//      housekeeping `--ink-mute`.
//
// The injected digest gets NONE of this (an emoji costs 2–3 tokens on
// OpenAI encodings and more on Claude's, a kind word costs one, and no
// legend is live for Codex/OpenCode/Grok). This file exists so the
// SPA — the one presenter with a screen — can render what the digest
// refuses, off the SAME projection fields.

import type {
  SlateKind,
  SlateLiveness,
  SlateOrigin,
} from "../api/slateTypes";
import type { IconName } from "@kb/ui/iconVerbs";

/// A tokens.css custom-property NAME (used as `var(--blue)`).
export type SlateColorToken =
  | "--accent"
  | "--blue"
  | "--warn"
  | "--ok"
  | "--danger"
  | "--ink-mute";

export type SlateGlyph = {
  /// The drawn icon. Always rendered `aria-hidden` (`SlateIcon`).
  icon: IconName;
  /// The text alternative — ALWAYS rendered beside the glyph.
  word: string;
  /// tokens.css custom-property name; `var(<token>)` at the call site.
  token: SlateColorToken;
};

/// Kind → glyph, word, colour family. The words are `Kind::word()`'s
/// capitals from kb-core, so the board and the digest name a post the
/// same thing.
export const KIND_GLYPHS: Readonly<Record<SlateKind, SlateGlyph>> = {
  // status — --accent
  now: { icon: "Clock", word: "NOW", token: "--accent" },
  warn: { icon: "Warn", word: "WARN", token: "--accent" },
  // work — --blue
  take: { icon: "Wrench", word: "TAKE", token: "--blue" },
  done: { icon: "Check", word: "DONE", token: "--blue" },
  hand: { icon: "Swap", word: "HAND", token: "--blue" },
  // questions — --warn
  ask: { icon: "Question", word: "ASK", token: "--warn" },
  answer: { icon: "Comment", word: "ANSWER", token: "--warn" },
  // knowledge — --ok
  found: { icon: "Search", word: "FOUND", token: "--ok" },
  idea: { icon: "Spark", word: "IDEA", token: "--ok" },
  // tried — --danger
  tried: { icon: "Stop", word: "TRIED", token: "--danger" },
  // housekeeping — --ink-mute
  drop: { icon: "Trash", word: "DROP", token: "--ink-mute" },
  mark: { icon: "Flag", word: "MARK", token: "--ink-mute" },
};

/// The STATE glyphs — the badges a card wears beside its kind. Same
/// contract: every one has a word.
export type SlateStateId =
  | "pin"
  | "mark"
  | "contested"
  | "live"
  | "stale"
  | "expired"
  | "human";

export const STATE_GLYPHS: Readonly<Record<SlateStateId, SlateGlyph>> = {
  pin: { icon: "Pin", word: "pinned", token: "--accent" },
  mark: { icon: "Flag", word: "marks", token: "--ink-mute" },
  contested: { icon: "Fork", word: "contested", token: "--danger" },
  // Full disc, half disc, dash: the three read apart without their colour.
  live: { icon: "Record", word: "live", token: "--ok" },
  stale: { icon: "Contrast", word: "stale?", token: "--warn" },
  expired: { icon: "Minus", word: "expired", token: "--ink-mute" },
  human: { icon: "User", word: "you", token: "--accent" },
};

/// Kind lookup. Total by construction (`SlateKind` is a closed union), but
/// the runtime fallback keeps a wire value the SPA has not learned yet from
/// rendering a blank card.
export function glyphForKind(kind: SlateKind): SlateGlyph {
  return (
    KIND_GLYPHS[kind] ?? {
      icon: "Note" as const,
      word: String(kind).toUpperCase(),
      token: "--ink-mute" as const,
    }
  );
}

/// Take liveness → its badge. `stale` renders `stale?` — the question mark
/// is the design's honesty about a derived, unconfirmed state.
export function glyphForLiveness(l: SlateLiveness): SlateGlyph {
  return STATE_GLYPHS[l];
}

/// `var(--token)` for a kind — the ONE place a card's accent is composed.
export function colorForKind(kind: SlateKind): string {
  return `var(${glyphForKind(kind).token})`;
}

/// Age → step (§10 "Size and fade"): under 8 h, under 2 d, older. The
/// stylesheet gives each step its own ink (`data-age` in slates.css). It is
/// never an opacity: that dims every colour on the card at once, and most
/// posts of a real board are days old, so most of it was below the contrast
/// a text needs.
export type SlateAgeStep = "fresh" | "aged" | "old";
export function ageStep(ageSecs: number): SlateAgeStep {
  if (!Number.isFinite(ageSecs) || ageSecs < 8 * 3600) return "fresh";
  return ageSecs < 2 * 86400 ? "aged" : "old";
}

/// The author chip's own text. `[you]` for a human post, `job:<ulid>` for
/// an import, `harness/session` for an agent — mirrors `Who::tag`, which
/// the daemon already composed; this is the fallback when a wire row
/// predates it.
export function authorChip(who: {
  origin: SlateOrigin;
  harness: string;
  session_short: string;
  job_id?: string;
  tag?: string;
}): string {
  if (who.tag) return who.tag;
  if (who.origin === "human") return "you";
  if (who.job_id) return `job:${who.job_id}`;
  return who.session_short
    ? `${who.harness}/${who.session_short}`
    : who.harness;
}
