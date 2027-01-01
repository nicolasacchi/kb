// RUNS - the size of a small terminal. Pure, and apart from the screen: the size is named before the
// screen's code is there.

/** What the daemon takes. */
const COLS = [20, 500] as const;
const ROWS = [5, 200] as const;
/** The terminal faces: the width of a letter and the height of a line, for one unit of text size. */
const LETTER = 0.6;
const LINE = 1.32;

const between = (v: number, [min, max]: readonly [number, number]): number => Math.min(max, Math.max(min, Math.floor(v) || min));

export function clampGrid(cols: number, rows: number): { cols: number; rows: number } {
  // A hair under a whole number is that number: both sides are measured.
  return { cols: between(cols + 0.01, COLS), rows: between(rows + 0.01, ROWS) };
}

/** The grid for a box of this size before its terminal is there to be measured. */
export function guessGrid(width: number, height: number, font: number): { cols: number; rows: number } {
  return clampGrid(width / (font * LETTER), height / (font * LINE));
}
