// Answering a terminal that asks, from its row in a list (`TermAnswer.tsx`) and from the phone's choice bar
// (`phone/ChoiceBar.tsx`): what is asked, as an answer has to name it, and which keys are offered. Pure: no
// React, no DOM. The keys come from `phone/choiceKeys.ts`; nothing here maps one, but the ones whose meaning
// is not on show are not offered (`answerKeys`).

import type { LiveStatusRow } from "../../api/sessions";
import type { HubRow } from "../hub/termHub";
import { requestKey, type ChoiceButton, type ChoicePlan } from "../phone/choiceKeys";
import type { AnswerExpect } from "../phone/driveApi";

export interface Asking {
  live: LiveStatusRow;
  /** Changes with the question (the choice bar's own key). */
  key: string;
  /** The question as the daemon compares it right before it writes the keys. */
  expect: AnswerExpect;
}

/**
 * The question `row` asks, or null when it asks none that can be answered from here: only a session that is
 * VERIFIED to be in this terminal counts, and only a block whose start is known (an answer names it).
 */
export function askingOf(row: HubRow): Asking | null {
  const { live } = row;
  if (row.run !== "needs" || live === null || !live.blocked || live.term !== row.term.id) return null;
  const expect = expectOf(live);
  return expect === null ? null : { live, key: `${live.session_id}|${requestKey(live)}`, expect };
}

/** The question a blocked session asks, as an answer names it; null when it is not known since when. */
export function expectOf(live: LiveStatusRow): AnswerExpect | null {
  const since = live.blocked_since_unix;
  if (typeof since !== "number") return null;
  return { session_id: live.session_id, blocked_since_unix: since, request: live.request ?? null };
}

/** `expect` for the press of `b`: with Enter it names the option that is marked. */
export function naming(expect: AnswerExpect, b: ChoiceButton, marked: string | null): AnswerExpect {
  return b.seq.includes("Enter") && marked !== null ? { ...expect, marked } : expect;
}

/** Up and Down only move the selection; any other key answers the question. */
export function movesOnly(b: ChoiceButton): boolean {
  return b.seq.every((k) => k === "Up" || k === "Down");
}

export const MOVED_COPY = "The selection changed. Check it and answer again.";

/** The most lines of the screen a row shows. */
export const SCREEN_LINES = 12;

/** A line of rules and box corners alone. */
const RULE_RE = /^[\s\u2500-\u257f=_-]+$/;

/** The end of the screen, where the prompt is, without its blank lines and the lines that only draw a box. */
export function promptLines(lines: readonly string[]): string[] {
  return lines.filter((l) => l !== "" && !RULE_RE.test(l)).slice(-SCREEN_LINES);
}

const FRAME_RE = /^[\s\u2500-\u257f]+|[\s\u2500-\u257f]+$/g;
/** omp's `nav.cursor` in each of its three symbol sets. */
const MARK_RE = /^[\u276f\uf054>]\s+(.+)$/;

/**
 * The option the program marks on the lines a row shows: what Enter would take. Null when no line has a
 * mark, or more than one: then nobody can say what Enter means. The daemon finds it again the same way
 * before it writes an Enter (`marked_option` in `crates/kb-server/src/routes/terms.rs`).
 */
export function markedOption(lines: readonly string[]): string | null {
  const found = lines.map((l) => MARK_RE.exec(l.replace(FRAME_RE, ""))?.[1]).filter((l) => l !== undefined);
  return found.length === 1 ? found[0] : null;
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
