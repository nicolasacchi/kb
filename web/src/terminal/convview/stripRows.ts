// How many bottom rows of the xterm stay visible under the Conversation view (the "strip": the
// agent's prompt box and footer, or the question it is asking).
//
// The prompt box grows UPWARD and the footer stays pinned, so the cursor row does not track the
// box's height (it sits on the last typed line). The floor follows the box's TOP RULE instead: the
// nearest line at or above the cursor made of >= 20 box-drawing dashes. Measured rule-to-bottom rows
// for 1 / 3 / 8 typed lines: 7 / 8 / 13 (40- and 24-row panes).
//
// A question is taller, may hold rules of its own, and leaves the cursor anywhere: it is found by its
// numbered choices, from the first one up to the rule above it. The reader must see all of it, so
// every doubt here is settled by a taller strip.

import type { ConvBuffer } from "./convTerm";

export const MIN_RULE_CHARS = 20;
/** The smallest strip, in rows. */
export const MIN_STRIP_ROWS = 6;
/** Rows of the grid the phone's view keeps above the strip. */
export const MIN_VIEW_ROWS = 4;

function mostly(text: string, glyph: string): boolean {
  let n = 0;
  let total = 0;
  for (const ch of text.trim()) {
    total += 1;
    if (ch === glyph) n += 1;
  }
  // Mostly dashes (a titled rule keeps a few label characters).
  return n >= MIN_RULE_CHARS && n >= total * 0.8;
}

const isRuleLine = (text: string): boolean => mostly(text, "─");
/** The dashed rule a question draws around a plan or a diff: its own top is further up. */
const isInnerRule = (text: string): boolean => mostly(text, "╌");
const isBoxBottom = (text: string): boolean => /^\s*[╰└┗]/.test(text);

type RowText = (row: number) => string;

const rowsOf =
  (buffer: ConvBuffer): RowText =>
  (row) =>
    buffer.getLine(buffer.baseY + row)?.translateToString(true) ?? "";

/**
 * How many rows at the bottom of the screen are empty: under both the last text and the cursor. A young
 * session's prompt box stands high with nothing under it; a caller that moves the terminal down by these
 * rows counts the strip from the last used one, and passes `rows - blankRowsBelow(...)` as `rows` to the
 * functions below.
 */
export function blankRowsBelow(buffer: ConvBuffer, rows: number): number {
  const text = rowsOf(buffer);
  const least = Math.min(Math.max(0, buffer.cursorY), rows - 1);
  let last = rows - 1;
  while (last > least && text(last).trim() === "") last -= 1;
  return rows - 1 - last;
}

/** The nearest rule at or above `from`, at most half the screen away. */
function ruleAbove(text: RowText, rows: number, from: number): number | null {
  const start = Math.min(Math.max(0, Math.trunc(from)), rows - 1);
  for (let row = start; row >= 0 && start - row < Math.floor(rows / 2); row -= 1) {
    if (isRuleLine(text(row))) return row;
  }
  return null;
}

/**
 * The top rule of the prompt box: the nearest one above the cursor. While the agent works the cursor
 * can be parked above the box; then the last rule on the screen is the box's bottom and the nearest
 * one above that is its top.
 */
function promptBoxTop(text: RowText, rows: number, cursorY: number): number | null {
  const direct = ruleAbove(text, rows, cursorY);
  if (direct !== null) return direct;
  const bottom = ruleAbove(text, rows, rows - 1);
  return bottom === null || bottom < 1 ? null : ruleAbove(text, rows, bottom - 1);
}

const FRAME = "\\s*(?:[│┃|]\\s*)?";
const CHOICE = new RegExp(`^${FRAME}(?:[❯›▶→>●○◉]\\s*)?(?:\\[.\\]\\s*)?(\\d{1,2})[.)]\\s+\\S`);
const PICKED = new RegExp(`^${FRAME}[❯›▶→]\\s*(?:\\[.\\]\\s*)?\\d{1,2}[.)]\\s+\\S`);
/** Every choice on one line: "Allow?  1. Yes   2. No". */
const INLINE_CHOICES = /(?:^|\s)1[.)]\s+\S.*\s2[.)]\s+\S/;

function choiceNumber(line: string): number | null {
  if (INLINE_CHOICES.test(line)) return 1;
  const m = CHOICE.exec(line);
  return m ? Number(m[1]) : null;
}

/** The rows of the last list of choices on the screen, or null. A prompt box under a list means it is only text. */
function choiceRows(text: RowText, rows: number): { first: number; picked: boolean } | null {
  let rules = 0;
  for (let row = rows - 1; row >= 0; row -= 1) {
    const line = text(row);
    if (isRuleLine(line)) {
      rules += 1;
      if (rules > 1) return null;
      continue;
    }
    let n = choiceNumber(line);
    if (n === null) continue;
    let first = row;
    let picked = PICKED.test(line);
    for (let up = row - 1; up >= 0 && n > 1; up -= 1) {
      const above = text(up);
      const m = choiceNumber(above);
      if (m === null || m >= n) continue;
      n = m;
      first = up;
      picked ||= PICKED.test(above);
    }
    return { first, picked };
  }
  return null;
}

/**
 * How many paragraphs above the choices belong to a question that draws no rule. The first is what is
 * asked about, however long; a further one longer than QUESTION_LEAD_ROWS is output, not a lead-in.
 */
const QUESTION_PARAGRAPHS = 2;
const QUESTION_LEAD_ROWS = 8;

/** The top of the block that `first` belongs to: the solid rule above it, else the paragraphs it is asked in. */
function blockTop(text: RowText, first: number): number {
  let inner = false;
  for (let row = first; row >= 0; row -= 1) {
    const line = text(row);
    if (isInnerRule(line)) inner = true;
    else if (isRuleLine(line)) return isBoxBottom(line) ? row + 1 : row;
  }
  // A dashed rule with no top in sight: the question is taller than the screen.
  if (inner) return 0;
  let top = first;
  let paragraphs = 0;
  let gap = 0;
  // The top without the paragraph being read, and that paragraph's last row.
  let before = first;
  let end = first;
  for (let row = first - 1; row >= 0; row -= 1) {
    if (text(row).trim() === "") {
      gap += 1;
      if (gap > 1) break;
      continue;
    }
    if (gap > 0) {
      paragraphs += 1;
      if (paragraphs > QUESTION_PARAGRAPHS) break;
      before = top;
      end = row;
    }
    if (paragraphs > 1 && end - row >= QUESTION_LEAD_ROWS) return before;
    gap = 0;
    top = row;
  }
  return top;
}

/** A question without numbered choices: from the last text on the screen, past the box's own bottom rule. */
function plainQuestionTop(text: RowText, rows: number): number | null {
  let last = rows - 1;
  while (last >= 0 && text(last).trim() === "") last -= 1;
  if (last < 0) return null;
  let below = 0;
  for (let row = last; row > 0 && below <= 2; row -= 1) {
    const line = text(row);
    if (isRuleLine(line)) return blockTop(text, row - 1);
    if (line.trim() !== "") below += 1;
  }
  return blockTop(text, last);
}

function questionTop(text: RowText, rows: number, blocked: boolean): number | null {
  const choices = choiceRows(text, rows);
  // Until the session is reported blocked, only a list with a selection mark is a question.
  if (choices && (blocked || choices.picked)) return blockTop(text, choices.first);
  return blocked ? plainQuestionTop(text, rows) : null;
}

/**
 * The first screen row (0-based) that must stay visible: the top of the prompt box, or of the whole
 * question the agent asks. Null when neither is recognised. `blocked`: the session waits for an answer.
 * Screen row r is buffer line `baseY + r`.
 */
export function promptTopRow(buffer: ConvBuffer, rows: number, blocked: boolean): number | null {
  const text = rowsOf(buffer);
  const prompt = promptBoxTop(text, rows, buffer.cursorY);
  const question = questionTop(text, rows, blocked);
  if (question === null) return prompt;
  return prompt === null ? question : Math.min(prompt, question);
}

export interface StripRowsIn {
  rows: number;
  cursorY: number;
  /** From `promptTopRow`. */
  topRow: number | null;
  /** The remembered/dragged strip in rows, or null. */
  dragged: number | null;
  /** Rows of the grid that must stay above the strip. */
  minViewRows?: number;
}

function clamp(x: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, x));
}

/**
 * The strip height in rows, or null when the floor leaves fewer than `minViewRows` rows of the grid.
 * With a top row: floor = rows - topRow, default = floor + 3, the dragged value wins when above the
 * floor, and the floor wins over the half-grid cap. Without one: the cursor formula
 * `rows - cursorY + 5`, clamped to 6..floor(rows/2).
 */
export function stripRowsFor(i: StripRowsIn): number | null {
  const { rows } = i;
  const half = Math.floor(rows / 2);
  if (i.topRow === null) {
    const base = i.dragged !== null ? i.dragged : rows - i.cursorY + 5;
    return clamp(base, MIN_STRIP_ROWS, half);
  }
  const floor = rows - i.topRow;
  const hard = rows - (i.minViewRows ?? MIN_VIEW_ROWS);
  if (floor > hard) return null;
  const want = Math.max(MIN_STRIP_ROWS, i.dragged !== null ? i.dragged : floor + 3);
  return Math.min(Math.max(want, floor), Math.max(half, floor), hard);
}
