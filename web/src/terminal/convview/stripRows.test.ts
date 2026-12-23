import { describe, expect, it } from "vitest";
import { FakeTerm } from "./fakeTerm.testkit";
import { blankRowsBelow, promptTopRow, stripRowsFor } from "./stripRows";

const RULE = "─".repeat(60);
const DASHED = "╌".repeat(60);

function box(rows: number, typed: 1 | 3 | 8): { term: FakeTerm; topRow: number | null } {
  const term = new FakeTerm(rows, 100);
  term.promptBox(typed);
  return { term, topRow: promptTopRow(term.buffer.active, rows, false) };
}

/** A screen that shows `lines` from its top; the cursor is on the last one unless said. */
function screen(rows: number, lines: readonly string[], cursorY = lines.length - 1): FakeTerm {
  const term = new FakeTerm(rows, 100);
  lines.forEach((l, r) => term.lines.set(100 + r, l));
  term.cursorY = cursorY;
  return term;
}
const top = (term: FakeTerm, blocked: boolean): number | null => promptTopRow(term.buffer.active, term.rows, blocked);
const put = (lines: readonly string[], row: number, line: string): string[] => lines.map((l, r) => (r === row ? line : l));
const output = (n: number): string[] => Array.from({ length: n }, (_, i) => `output ${i}`);

describe("promptTopRow: the prompt box", () => {
  it.each([
    [40, 1, 33],
    [40, 3, 32],
    [40, 8, 27],
    [24, 1, 17],
    [24, 3, 16],
    [24, 8, 11],
  ] as const)("is the top rule of a %i-row pane with %i typed lines (row %i)", (rows, typed, want) => {
    expect(box(rows, typed).topRow).toBe(want);
  });

  it("looks at most half the screen above the cursor", () => {
    const lines = Array.from({ length: 24 }, () => "text");
    expect(top(screen(24, put(lines, 8, RULE), 19), false)).toBe(8);
    expect(top(screen(24, put(lines, 7, RULE), 19), false)).toBeNull();
  });

  it("a rule is mostly dashes, 20 at least: a titled one counts, dashes among prose do not", () => {
    const lines = Array.from({ length: 24 }, () => "text");
    const at = (l: string): number | null => top(screen(24, put(lines, 16, l), 19), false);
    expect(at("─".repeat(19))).toBeNull();
    expect(at("─".repeat(20))).toBe(16);
    expect(at(`─── plan ${"─".repeat(40)}`)).toBe(16);
    expect(at(`${"─".repeat(20)}          some prose text here that is long`)).toBeNull();
  });

  it("a cursor parked above the box while the agent works still finds the box, from the bottom", () => {
    expect(top(screen(12, [...output(5), RULE, "> ", RULE, "  hint"], 1), false)).toBe(5);
  });

  it("is null when the buffer has no lines", () => {
    expect(top(new FakeTerm(24, 100), false)).toBeNull();
  });
});

describe("promptTopRow: a question shows whole", () => {
  const CHOICES = [" Do you want to proceed?", " ❯ 1. Yes", "   2. Yes, and don't ask again", "   3. No", "", " Esc to cancel"];

  it("from its top rule, however tall it is, before and after the session says it is blocked", () => {
    const term = screen(40, [...output(3), RULE, " Bash command", "", ...output(24), "", ...CHOICES]);
    expect(top(term, false)).toBe(3);
    expect(top(term, true)).toBe(3);
  });

  it("past a rule inside the question: the choices under it go on from the ones above it", () => {
    const term = screen(24, [...output(4), RULE, " Which library?", "❯ 1. one", "  2. two", RULE, "  3. Chat about this", "", "Enter to select"], 6);
    expect(top(term, true)).toBe(4);
    term.cursorY = 9;
    expect(top(term, true)).toBe(4);
  });

  it("past the dashed rules around a diff; with no top in sight it is the whole screen", () => {
    expect(top(screen(24, [...output(2), RULE, " Edit file", DASHED, "+ a", DASHED, ...CHOICES]), true)).toBe(2);
    expect(top(screen(24, ["+ a", "+ b", DASHED, ...CHOICES]), true)).toBe(0);
  });

  it("inside a box: from its top border, not the bottom border the cursor is under", () => {
    const framed = [...output(6), RULE, " Pick one", " → alpha", "   beta", RULE, "  hint"];
    expect(top(screen(24, framed), true)).toBe(6);
  });

  it("without a rule: the paragraph asked about and a short lead-in, never the output above them", () => {
    const ask = ["Bash wants to run:", "    cargo test", "", "Allow?  1. Yes   2. Yes, always   3. No"];
    expect(top(screen(40, [...output(20), "", ...ask]), true)).toBe(21);
    expect(top(screen(40, [...output(20), "", "One thing first.", "", ...ask]), true)).toBe(21);
  });

  it("a numbered list in an answer above the prompt box is not a question", () => {
    const term = screen(24, ["Next steps:", "1. first", "2. second", ...output(6), RULE, "> ", RULE, "  hint"], 10);
    expect(top(term, false)).toBe(9);
    expect(top(term, true)).toBe(9);
  });
});

describe("blankRowsBelow", () => {
  it("counts the rows under the last text, whatever stands above", () => {
    expect(blankRowsBelow(screen(24, ["welcome", "", RULE, "> ", RULE, "  hint"], 3).buffer.active, 24)).toBe(18);
    expect(blankRowsBelow(box(24, 1).term.buffer.active, 24)).toBe(0);
  });

  it("the cursor's row is in use even when it is empty", () => {
    expect(blankRowsBelow(screen(24, ["$"], 10).buffer.active, 24)).toBe(13);
    expect(blankRowsBelow(new FakeTerm(24, 100).buffer.active, 24)).toBe(23);
  });
});

describe("stripRowsFor", () => {
  it.each([
    [40, 1, 10],
    [40, 3, 11],
    [40, 8, 16],
    [24, 1, 10],
    [24, 3, 11],
  ] as const)("default is the floor plus 3 (%i rows, %i lines -> %i)", (rows, typed, want) => {
    const { term, topRow } = box(rows, typed);
    expect(stripRowsFor({ rows, cursorY: term.cursorY, topRow, dragged: null })).toBe(want);
  });

  it("the floor beats the half-grid cap", () => {
    const { term, topRow } = box(24, 8);
    expect(stripRowsFor({ rows: 24, cursorY: term.cursorY, topRow, dragged: null })).toBe(13);
  });

  it("without a top row the cursor decides, between 6 rows and half the grid", () => {
    const at = (cursorY: number): number | null => stripRowsFor({ rows: 24, cursorY, topRow: null, dragged: null });
    expect([at(18), at(23), at(2)]).toEqual([11, 6, 12]);
  });

  it("is null when the floor leaves fewer rows than the caller needs", () => {
    const at = (topRow: number, minViewRows?: number): number | null => stripRowsFor({ rows: 24, cursorY: 20, topRow, dragged: null, minViewRows });
    expect(at(3)).toBeNull();
    expect(at(4)).toBe(20);
    expect(at(0, 0)).toBe(24);
  });

  it("a dragged value wins above the floor, up to half the grid, and the floor wins below it", () => {
    const at = (dragged: number): number | null => stripRowsFor({ rows: 40, cursorY: 34, topRow: 33, dragged });
    expect([at(15), at(5), at(36)]).toEqual([15, 7, 20]);
  });
});
