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

/** The most characters of a line that are shown. A prompt's lines are never longer: the daemon gives none then. */
export const SHOWN_COLS = 500;

/** Characters without a width, and those that turn the order of the text round. */
const UNSEEN_RE = /[\u00ad\u061c\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/g;

/**
 * `lines` as they are shown: a command must read here as it reads to the program, so a character that hides or
 * reorders text shows as a mark, and a line that is cut says so.
 */
export function shownLines(lines: readonly string[]): string[] {
  return lines.map((line) => {
    const chars = [...line.replace(UNSEEN_RE, "\ufffd")];
    return chars.length > SHOWN_COLS ? `${chars.slice(0, SHOWN_COLS).join("")}\u2026` : chars.join("");
  });
}

/** The marks the daemon knows (`MARKS` in `crates/kb-server/src/terminal/ask.rs`). */
const MARK_RE = /^\s*[\u276f\uf054]\s+(.+)$/;
const NUMBER_RE = /^\s*(?:[\u276f\uf054]\s+)?([1-9])[.)]\s+(.+)$/;

/** The option a prompt marks: what Enter would take. Null when no line has a mark, or more than one. */
export function markedOption(prompt: readonly string[]): string | null {
  const found = prompt.map((line) => MARK_RE.exec(line)?.[1]).filter((label) => label !== undefined);
  return found.length === 1 ? found[0] : null;
}

/** A digit names its option by itself. */
export const isDigit = (b: ChoiceButton): boolean => /^[1-9]$/.test(b.id);

/**
 * `keys` for this prompt: a digit is named with the words of its option, "1. Yes" (the lowest line that has it
 * counts), and one that the prompt has no option for is left out.
 */
export function withOptions(keys: readonly ChoiceButton[], prompt: readonly string[]): ChoiceButton[] {
  const words = new Map<string, string>();
  for (const line of prompt) {
    const m = NUMBER_RE.exec(line);
    if (m !== null) words.set(m[1], `${m[1]}. ${m[2]}`);
  }
  return keys.flatMap((b) => {
    if (!isDigit(b)) return [b];
    const aria = words.get(b.id);
    return aria === undefined ? [] : [{ ...b, aria }];
  });
}

/** The most characters that a program draws before the words of an option: a dot, a check mark (as in `ask.rs`). */
const MARKER_CHARS = 4;
/** Enough of an option to know it by, before a narrow box wraps it. */
const HEAD_CHARS = 16;
/** The report has the words as the agent wrote them; omp draws their Markdown (`unstyled` in `ask.rs`). */
const unstyled = (text: string): string => text.replace(/[`*_~]/g, "");

/**
 * The reported `options`, unless `prompt` asks something else by now: of a form with several questions only the
 * first is reported, and its options say nothing about the ones after it.
 */
export function optionsOf(options: readonly string[], prompt: readonly string[]): string[] {
  const rows = prompt.map((line) => unstyled(MARK_RE.exec(line)?.[1] ?? line).trimStart());
  const asked = (option: string): boolean => {
    const head = [...unstyled(option)].slice(0, HEAD_CHARS).join("").trim();
    return rows.some((row) => {
      const at = row.indexOf(head);
      return at >= 0 && at <= MARKER_CHARS;
    });
  };
  return prompt.length === 0 || options.every(asked) ? [...options] : [];
}

/** The key that refuses, the only one that may answer an abridged prompt. */
export const refuses = (b: ChoiceButton): boolean => b.seq.length === 1 && b.seq[0] === "Esc";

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

/** PERMCARD: the words of the two answers that every permission question has. */
export const ALLOW_ONCE = "Allow once";
export const DENY = "Deny";

export interface PermissionKey {
  key: ChoiceButton;
  label: string;
  place: "allow" | "deny" | "other" | "move";
}

/** A choice of the program that allows this one call and nothing more. */
const PLAIN_YES = /^(?:yes|approve(?: once)?)$/i;
/** One that refuses: Esc does the same, and has its own button. */
const PLAIN_NO = /^(?:no\b|deny$)/i;

/**
 * The answers of a permission question among the `keys` on offer, in one order and with the same words for every
 * program: Allow once, Deny, then what else the program offers in its own words, then omp's two arrows. `seen`: the
 * prompt was read; until then no key counts, and Claude's first digit holds the place of Allow once.
 */
export function permissionKeys(keys: readonly ChoiceButton[], seen: boolean): PermissionKey[] {
  const deny = keys.filter(refuses).map((key) => ({ key, label: DENY, place: "deny" as const }));
  const digits = keys.filter(isDigit);
  const allow: PermissionKey[] = [];
  const other: PermissionKey[] = [];
  if (!seen) {
    for (const key of digits.slice(0, 1)) allow.push({ key, label: ALLOW_ONCE, place: "allow" });
    return [...allow, ...deny];
  }
  const enter = keys.filter((b) => b.id === "Enter");
  for (const key of [...digits, ...enter]) {
    const words = key.aria.replace(/^[1-9]\. /, "").trim();
    if (PLAIN_NO.test(words)) continue;
    if (PLAIN_YES.test(words) && allow.length === 0) allow.push({ key, label: ALLOW_ONCE, place: "allow" });
    else other.push({ key, label: words, place: "other" });
  }
  const moves = keys.filter(movesOnly).map((key) => ({ key, label: key.aria, place: "move" as const }));
  return [...allow, ...deny, ...other, ...moves];
}
