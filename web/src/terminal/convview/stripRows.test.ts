import { describe, expect, it } from "vitest";
import { FakeTerm } from "./fakeTerm.testkit";
import { findRuleRow, stripRowsFor } from "./stripRows";

function box(rows: number, typed: 1 | 3 | 8): { term: FakeTerm; ruleRow: number | null } {
  const term = new FakeTerm(rows, 100);
  term.promptBox(typed);
  return { term, ruleRow: findRuleRow(term.buffer.active, rows) };
}

describe("findRuleRow", () => {
  it.each([
    [40, 1, 33],
    [40, 3, 32],
    [40, 8, 27],
    [24, 1, 17],
    [24, 3, 16],
    [24, 8, 11],
  ] as const)("finds the top rule of a %i-row pane with %i typed lines (row %i)", (rows, typed, want) => {
    expect(box(rows, typed).ruleRow).toBe(want);
  });

  it("scans up from the cursor, so the bottom rule below it is never taken", () => {
    const { term, ruleRow } = box(24, 3);
    expect(term.cursorY).toBe(19);
    expect(ruleRow).toBe(16);
  });

  it("bounds the scan to half the grid above the cursor", () => {
    const term = new FakeTerm(24, 100);
    term.cursorY = 19;
    for (let r = 0; r < 24; r += 1) term.lines.set(100 + r, "text");
    term.lines.set(100 + 8, "─".repeat(40)); // 11 rows above: inside
    expect(findRuleRow(term.buffer.active, 24)).toBe(8);
    term.lines.set(100 + 8, "text");
    term.lines.set(100 + 7, "─".repeat(40)); // 12 rows above: outside
    expect(findRuleRow(term.buffer.active, 24)).toBeNull();
  });

  it("needs 20 consecutive dashes", () => {
    const term = new FakeTerm(24, 100);
    term.cursorY = 19;
    for (let r = 0; r < 24; r += 1) term.lines.set(100 + r, "text");
    term.lines.set(100 + 17, "─".repeat(19));
    expect(findRuleRow(term.buffer.active, 24)).toBeNull();
    term.lines.set(100 + 17, "─".repeat(20));
    expect(findRuleRow(term.buffer.active, 24)).toBe(17);
  });

  it("returns null when the buffer has no lines", () => {
    expect(findRuleRow(new FakeTerm(24, 100).buffer.active, 24)).toBeNull();
  });
});

describe("stripRowsFor", () => {
  const base = { dragged: null, floorOn: true } as const;

  it.each([
    [40, 1, 10],
    [40, 3, 11],
    [40, 8, 16],
    [24, 1, 10],
    [24, 3, 11],
  ] as const)("default is the floor plus 3 (%i rows, %i lines -> %i)", (rows, typed, want) => {
    const { term, ruleRow } = box(rows, typed);
    expect(stripRowsFor({ ...base, rows, cursorY: term.cursorY, ruleRow })).toBe(want);
  });

  it("an 8-line box on 24 rows: the floor (13) beats the half-grid cap (12)", () => {
    const { term, ruleRow } = box(24, 8);
    expect(stripRowsFor({ ...base, rows: 24, cursorY: term.cursorY, ruleRow })).toBe(13);
  });

  it("the cursor formula alone would leave an 8-line box under the view", () => {
    const { term } = box(24, 8);
    expect(stripRowsFor({ ...base, rows: 24, cursorY: term.cursorY, ruleRow: null })).toBeLessThan(13);
  });

  it("a titled rule counts, a line with a few dashes among text does not", () => {
    const { term } = box(24, 3);
    term.lines.set(100 + 16, "─── plan " + "─".repeat(40));
    expect(findRuleRow(term.buffer.active, 24)).toBe(16);
    term.lines.set(100 + 16, "─".repeat(20) + " ".repeat(10) + "some prose text here that is long");
    expect(findRuleRow(term.buffer.active, 24)).not.toBe(16);
  });

  it("falls back to the cursor formula when no rule is found", () => {
    expect(stripRowsFor({ ...base, rows: 24, cursorY: 18, ruleRow: null })).toBe(11);
    expect(stripRowsFor({ ...base, rows: 40, cursorY: 34, ruleRow: null })).toBe(11);
  });

  it("the fallback is clamped to 6..half", () => {
    expect(stripRowsFor({ ...base, rows: 24, cursorY: 23, ruleRow: null })).toBe(6);
    expect(stripRowsFor({ ...base, rows: 24, cursorY: 2, ruleRow: null })).toBe(12);
  });

  it("a floor beyond rows - 4 returns null (the caller closes), at the boundary it does not", () => {
    expect(stripRowsFor({ ...base, rows: 24, cursorY: 20, ruleRow: 3 })).toBeNull(); // floor 21 > 20
    expect(stripRowsFor({ ...base, rows: 24, cursorY: 20, ruleRow: 4 })).toBe(20); // floor 20
  });

  it("a dragged value wins above the floor and the floor wins below it", () => {
    expect(stripRowsFor({ rows: 40, cursorY: 34, ruleRow: 33, dragged: 15, floorOn: true })).toBe(15);
    expect(stripRowsFor({ rows: 40, cursorY: 34, ruleRow: 33, dragged: 5, floorOn: true })).toBe(7);
  });

  it("a dragged value is still capped at half the grid when the floor is below it", () => {
    expect(stripRowsFor({ rows: 40, cursorY: 34, ruleRow: 33, dragged: 36, floorOn: true })).toBe(20);
  });

  it("floorOn=false ignores the rule", () => {
    expect(stripRowsFor({ rows: 24, cursorY: 19, ruleRow: 11, dragged: null, floorOn: false })).toBe(10);
    expect(stripRowsFor({ rows: 24, cursorY: 19, ruleRow: 11, dragged: 8, floorOn: false })).toBe(8);
  });
});
