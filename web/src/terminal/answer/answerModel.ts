// Answering a terminal that asks, from its row in a list (`TermAnswer.tsx`) and from the phone's choice bar
// (`phone/ChoiceBar.tsx`): what is asked, and which keys are offered. Pure: no React, no DOM. The keys come from
// `phone/choiceKeys.ts`; nothing here maps one, but the ones whose meaning is not on show are not offered
// (`answerKeys`).

import type { LiveStatusRow } from "../../api/sessions";
import type { HubRow } from "../hub/termHub";
import { requestKey, type ChoiceButton, type ChoicePlan } from "../phone/choiceKeys";

export interface Asking {
  live: LiveStatusRow;
  /** Changes with the question. */
  key: string;
}

/**
 * The question `row` asks, or null when it asks none that can be answered from here: only a session that is
 * VERIFIED to be in this terminal counts.
 */
export function askingOf(row: HubRow): Asking | null {
  const { live } = row;
  if (row.run !== "needs" || live === null || !live.blocked || live.term !== row.term.id) return null;
  return { live, key: `${live.session_id}|${requestKey(live)}` };
}

/** Up and Down only move the selection; any other key answers the question. */
export function movesOnly(b: ChoiceButton): boolean {
  return b.seq.every((k) => k === "Up" || k === "Down");
}

/** The most lines of a prompt that are shown, and of a line. */
export const SHOWN_LINES = 40;
export const SHOWN_COLS = 500;

/** `lines` as they are shown. What is left out is said: an answer is for all of it. */
export function shownLines(lines: readonly string[]): string[] {
  const kept = lines.slice(-SHOWN_LINES).map((line) => {
    const chars = [...line];
    return chars.length > SHOWN_COLS ? `${chars.slice(0, SHOWN_COLS).join("")}\u2026` : line;
  });
  return lines.length > SHOWN_LINES ? ["\u2026", ...kept] : kept;
}

/** The marks the daemon knows (`MARKS` in `crates/kb-server/src/terminal/ask.rs`). */
const MARK_RE = /^\s*[\u276f\uf054]\s+(.+)$/;
const NUMBER_RE = /^\s*(?:[\u276f\uf054]\s+)?([1-9])[.)]\s+(.+)$/;

/** The option a prompt marks: what Enter would take. Null when no line has a mark, or more than one. */
export function markedOption(prompt: readonly string[]): string | null {
  const found = prompt.map((line) => MARK_RE.exec(line)?.[1]).filter((label) => label !== undefined);
  return found.length === 1 ? found[0] : null;
}

/** `b` named with the words of its option where the prompt says them: "1. Yes". The lowest one counts. */
export function withOption(b: ChoiceButton, prompt: readonly string[]): ChoiceButton {
  for (let i = prompt.length - 1; i >= 0; i -= 1) {
    const m = NUMBER_RE.exec(prompt[i]);
    if (m !== null && m[1] === b.id) return { ...b, aria: `${m[1]}. ${m[2]}` };
  }
  return b;
}

/** A digit names its option by itself. */
export const isDigit = (b: ChoiceButton): boolean => /^[1-9]$/.test(b.id);

/**
 * The keys of `plan` that are offered, and nothing whose meaning is not on show:
 *
 *   * where every option has its digit, the digits and the keys that name their answer; no Enter, Up or Down;
 *   * else the keys that name their answer, Up and Down, and Enter with the words of the option it takes
 *     (`marked`); last, so that no other key moves when those words change;
 *   * with no marked option, only the keys that name their answer.
 */
export function answerKeys(plan: ChoicePlan, marked: string | null): ChoiceButton[] {
  if (plan.mode !== "keys") return [];
  const named = plan.buttons.filter((b) => !b.seq.includes("Enter") && !movesOnly(b));
  if (named.some(isDigit) || marked === null) return named;
  const enter = plan.buttons.filter((b) => b.id === "Enter").map((b) => ({ id: b.id, label: marked, aria: marked, seq: b.seq }));
  return [...named, ...plan.buttons.filter(movesOnly), ...enter];
}
