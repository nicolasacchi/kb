import { describe, expect, it } from "vitest";
import { matchCountText, matchIds, searchText, shownRows, stepMatch } from "./convSearch";
import { mkRow } from "./convServer.testkit";

const rows = [
  mkRow(1, 3, { prompt: "Fix the Parser", answer: "done with parser" }),
  mkRow(2, 6, { prompt: "write docs", answer: "the PARSER is documented", asks: [{ kind: "ask", q: "ok?", options: [], answer: null, pending: false }] }),
  mkRow(3, 9, { prompt: "unrelated", answer: null }),
  mkRow(4, 12, { prompt: "parser again", answer: "ok" }),
];

describe("search text and matches", () => {
  it("searches prompt and answer, case-insensitively", () => {
    expect(matchIds(rows, "parser", false)).toEqual([rows[0].id, rows[1].id, rows[3].id]);
    expect(matchIds(rows, "  PARSER ", false)).toHaveLength(3);
  });
  it("a row with no answer contributes its prompt only", () => {
    expect(searchText(rows[2], false)).toBe("unrelated");
    expect(matchIds(rows, "unrelated", false)).toEqual([rows[2].id]);
  });
  it("Mine only matches the prompt, never the answer", () => {
    expect(matchIds(rows, "documented", false)).toEqual([rows[1].id]);
    expect(matchIds(rows, "documented", true)).toEqual([]);
    expect(matchIds(rows, "parser", true)).toEqual([rows[0].id, rows[3].id]);
  });
  it("an empty or blank query matches nothing", () => {
    expect(matchIds(rows, "", false)).toEqual([]);
    expect(matchIds(rows, "   ", false)).toEqual([]);
  });
});

describe("composition with the radio filter", () => {
  it("All keeps every row; Questions and Answers narrow first, then the search runs over what is left", () => {
    expect(matchIds(shownRows(rows, "all"), "parser", false)).toHaveLength(3);
    expect(matchIds(shownRows(rows, "questions"), "parser", false)).toEqual([rows[1].id]);
    expect(matchIds(shownRows(rows, "answers"), "parser", false)).toEqual([rows[0].id, rows[1].id, rows[3].id]);
    expect(matchIds(shownRows(rows, "answers"), "unrelated", false)).toEqual([]);
  });
  it("Mine only composes with each filter", () => {
    expect(matchIds(shownRows(rows, "questions"), "parser", true)).toEqual([]);
    expect(matchIds(shownRows(rows, "answers"), "parser", true)).toEqual([rows[0].id, rows[3].id]);
  });
});

describe("next / previous", () => {
  it("wraps in both directions", () => {
    expect(stepMatch(3, 0, 1)).toBe(1);
    expect(stepMatch(3, 2, 1)).toBe(0);
    expect(stepMatch(3, 0, -1)).toBe(2);
    expect(stepMatch(3, 1, -1)).toBe(0);
  });
  it("starts at the first (next) or last (previous) when nothing is current", () => {
    expect(stepMatch(3, -1, 1)).toBe(0);
    expect(stepMatch(3, -1, -1)).toBe(2);
  });
  it("no matches stays -1", () => {
    expect(stepMatch(0, -1, 1)).toBe(-1);
  });
  it("count text is 1-based", () => {
    expect(matchCountText(3, 0)).toBe("1 of 3");
    expect(matchCountText(3, 2)).toBe("3 of 3");
    expect(matchCountText(0, -1)).toBe("0 matches");
  });
});
