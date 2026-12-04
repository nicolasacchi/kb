// CVTRIG - how many bottom rows of the xterm stay visible under the
// Conversation view (the "strip": the agent's prompt box and footer).
//
// The prompt box grows UPWARD and the footer stays pinned, so the cursor row
// does not track the box's height (it sits on the last typed line). The floor
// follows the box's TOP RULE instead: the nearest line at or above the cursor
// made of >= 20 box-drawing dashes. Measured rule-to-bottom rows for 1 / 3 / 8
// typed lines: 7 / 8 / 13 (40- and 24-row panes).

import type { ConvBuffer } from "./convTerm";

export const MIN_RULE_CHARS = 20;
/** The smallest strip, in rows. */
export const MIN_STRIP_ROWS = 6;
/** Rows the view always keeps above the strip (a floor beyond rows - 4 closes the view). */
export const MIN_VIEW_ROWS = 4;

const RULE = "─";

function isRuleLine(text: string): boolean {
  const t = text.trim();
  let n = 0;
  let total = 0;
  for (const ch of t) {
    total += 1;
    if (ch === RULE) n += 1;
  }
  // Mostly dashes (a titled rule keeps a few label characters).
  return n >= MIN_RULE_CHARS && n >= total * 0.8;
}

/**
 * The 0-based screen row of the prompt box's top rule, or null. Scans upward
 * from the cursor row, at most `floor(rows/2)` rows, for the nearest rule line.
 * Screen row r is buffer line `baseY + r`.
 */
export function findRuleRow(buffer: ConvBuffer, rows: number): number | null {
  const bound = Math.floor(rows / 2);
  const start = Math.min(Math.max(0, Math.trunc(buffer.cursorY)), rows - 1);
  for (let k = 0; k < bound; k += 1) {
    const row = start - k;
    if (row < 0) return null;
    const line = buffer.getLine(buffer.baseY + row);
    if (line && isRuleLine(line.translateToString(true))) return row;
  }
  return null;
}

export interface StripRowsIn {
  rows: number;
  cursorY: number;
  /** From `findRuleRow`, or null when none was found. */
  ruleRow: number | null;
  /** The operator's remembered/dragged strip in rows, or null. */
  dragged: number | null;
  floorOn: boolean;
}

function clamp(x: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, x));
}

/**
 * The strip height in rows, or null when the floor leaves fewer than
 * MIN_VIEW_ROWS rows for the view (the caller closes: raw scrolling).
 * With a rule: floor = rows - ruleRow, default = floor + 3, the dragged value
 * wins when above the floor, and the floor wins over the half-grid cap up to
 * rows - 4. Without one (or with the floor off): the cursor formula
 * `rows - cursorY + 5`, clamped to 6..floor(rows/2).
 */
export function stripRowsFor(i: StripRowsIn): number | null {
  const { rows } = i;
  const half = Math.floor(rows / 2);
  if (i.ruleRow === null || !i.floorOn) {
    const base = i.dragged !== null ? i.dragged : rows - i.cursorY + 5;
    return clamp(base, MIN_STRIP_ROWS, half);
  }
  const floor = rows - i.ruleRow;
  const hard = rows - MIN_VIEW_ROWS;
  if (floor > hard) return null;
  const want = Math.max(MIN_STRIP_ROWS, i.dragged !== null ? i.dragged : floor + 3);
  return Math.min(Math.max(want, floor), Math.max(half, floor), hard);
}
