import { describe, expect, it } from "vitest";
import { matchCountText, matchIds, mergeFindHits, missingBookmarks, noteMatchIds, searchText, shownRows, stepMatch } from "./convSearch";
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

describe("CONV2 bookmark selector composes with the radio filter, search and Mine only", () => {
  const marked = new Set([rows[0].id, rows[1].id, rows[3].id]);
  it("the Bookmarks filter selects the bookmarked rows first, in row order", () => {
    expect(shownRows(rows, "bookmarks", marked).map((r) => r.id)).toEqual([rows[0].id, rows[1].id, rows[3].id]);
    expect(shownRows(rows, "bookmarks", new Set()).map((r) => r.id)).toEqual([]);
    expect(shownRows(rows, "bookmarks").map((r) => r.id)).toEqual([]);
  });
  it("search runs only within the bookmarked rows", () => {
    const shown = shownRows(rows, "bookmarks", marked);
    expect(matchIds(shown, "unrelated", false)).toEqual([]);
    expect(matchIds(shown, "parser", false)).toEqual([rows[0].id, rows[1].id, rows[3].id]);
  });
  it("Mine only narrows the search inside the bookmarked rows to prompts", () => {
    const shown = shownRows(rows, "bookmarks", marked);
    expect(matchIds(shown, "documented", true)).toEqual([]);
    expect(matchIds(shown, "parser", true)).toEqual([rows[0].id, rows[3].id]);
  });
  it("the other radio filters ignore the bookmark set", () => {
    expect(shownRows(rows, "questions", marked).map((r) => r.id)).toEqual([rows[1].id]);
    expect(shownRows(rows, "all", marked)).toHaveLength(4);
  });
  it("a bookmarked id with no held row is reported missing, never dropped from the list of ids", () => {
    const ids = [rows[0].id, "t-ffffffffffff"];
    expect(missingBookmarks(rows, ids)).toEqual(["t-ffffffffffff"]);
    expect(missingBookmarks(rows, [])).toEqual([]);
  });
});

describe("CONV3 notes in the search", () => {
  const notes = { [rows[2].id]: "ask about the Zebra later", [rows[0].id]: "parser rewrite note" };
  it("a note is searched with the prompt and answer", () => {
    expect(searchText(rows[2], false, "my note")).toBe("unrelated\nmy note");
    expect(matchIds(rows, "zebra", false, notes)).toEqual([rows[2].id]);
    expect(matchIds(rows, "zebra", false)).toEqual([]);
    expect(matchIds(rows, "rewrite", false, notes)).toEqual([rows[0].id]);
  });
  it("Mine only still hides the answer text but keeps the notes searchable", () => {
    const withAnswerNote = { [rows[1].id]: "second thought" };
    expect(matchIds(rows, "documented", true, withAnswerNote)).toEqual([]);
    expect(matchIds(rows, "second thought", true, withAnswerNote)).toEqual([rows[1].id]);
  });
  it("noteMatchIds matches the notes alone, held or not, and an empty query matches nothing", () => {
    const withUnloaded = { ...notes, "t-ffffffffffff": "Zebra on an unloaded turn" };
    expect(noteMatchIds(withUnloaded, " ZEBRA ").sort()).toEqual([rows[2].id, "t-ffffffffffff"].sort());
    expect(noteMatchIds(withUnloaded, "")).toEqual([]);
    expect(noteMatchIds({}, "zebra")).toEqual([]);
  });
  it("mergeFindHits lists the server matches then the note-only turns, ordered by ordinal, unloaded last", () => {
    const server = [
      { n: 3, id: rows[0].id, field: "prompt", excerpt: "Fix the Parser" },
      { n: 12, id: rows[3].id, field: "answer", excerpt: "…parser…", left_behind: true },
    ];
    const withUnloaded = { [rows[0].id]: "parser note on a listed turn", [rows[2].id]: "parser follow-up", "t-ffffffffffff": "parser on an unloaded turn" };
    const hits = mergeFindHits(server, withUnloaded, "parser", rows);
    expect(hits.map((h) => [h.id, h.n, h.field])).toEqual([
      [rows[0].id, 3, "prompt"],
      [rows[2].id, 9, "note"],
      [rows[3].id, 12, "answer"],
      ["t-ffffffffffff", null, "note"],
    ]);
    expect(hits[1].excerpt).toBe("parser follow-up");
    expect(hits.map((h) => h.leftBehind === true)).toEqual([false, false, true, false]);
  });
  it("mergeFindHits maps an unknown server field to prompt and cuts a long note excerpt", () => {
    const long = `parser ${"x".repeat(400)}`;
    const hits = mergeFindHits([{ n: 3, id: rows[0].id, field: "weird", excerpt: "e" }], { [rows[1].id]: long }, "parser", rows);
    expect(hits[0].field).toBe("prompt");
    expect(hits[1].excerpt.length).toBe(160);
    expect(hits[1].excerpt.endsWith("…")).toBe(true);
  });
});
