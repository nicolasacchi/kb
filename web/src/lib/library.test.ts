import { describe, expect, it } from "vitest";
import { docWord, documents, isFiltered, isPlainLibrary, NO_FILTERS, plainDay } from "./library";

const at = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime();
const secs = (ms: number) => Math.floor(ms / 1000);
const P = (q: string) => new URLSearchParams(q);

describe("what the address asks for", () => {
  it("is the opening page only without a filter, a folder or an order of its own", () => {
    expect(isPlainLibrary(P("kb=canon"))).toBe(true);
    expect(isPlainLibrary(P("kb=canon&since=all&sort=recent"))).toBe(true);
    for (const q of ["folder=a", "tags=x", "caps=svg", "q=hi", "category=note", "read=read", "from=1", "to=1", "ids=a", "index=1", "since=7d"]) {
      expect(isFiltered(P(q)), q).toBe(true);
      expect(isPlainLibrary(P(q)), q).toBe(false);
    }
    expect(isPlainLibrary(P("sort=title"))).toBe(false);
    expect(isPlainLibrary(P("dir=asc"))).toBe(false);
  });

  it("taking the filters away leaves the folder, the view and the corpus alone", () => {
    expect(Object.keys(NO_FILTERS)).not.toEqual(expect.arrayContaining(["folder"]));
    expect(Object.keys(NO_FILTERS)).toEqual(expect.arrayContaining(["tags", "caps", "q", "category", "read", "from", "to", "ids", "index", "since"]));
    expect(NO_FILTERS).not.toHaveProperty("view");
    expect(NO_FILTERS).not.toHaveProperty("kb");
  });
});

describe("the word on a row", () => {
  it("follows the read state the server derived, never the percentage", () => {
    expect(docWord({ read_state: "read", read_pct: 30 }, 0)).toEqual({ kind: "read", word: "read" });
    expect(docWord({ read_state: "in_progress", read_pct: 40.4 }, 0)).toEqual({ kind: "reading", word: "reading 40 %" });
    expect(docWord({ read_state: "in_progress" }, 0)).toEqual({ kind: "reading", word: "reading" });
    expect(docWord({ read_state: "unread", read_pct: 95 }, null)).toBeNull();
  });

  it("says new only for a document that came after the last visit and was never opened", () => {
    expect(docWord({ first_indexed_unix: 200 }, 100)).toEqual({ kind: "new", word: "new" });
    expect(docWord({ mtime_unix: 200 }, 100)).toEqual({ kind: "new", word: "new" });
    // An old document that was changed since is not a new one.
    expect(docWord({ first_indexed_unix: 50, mtime_unix: 200 }, 100)).toBeNull();
    expect(docWord({ first_indexed_unix: 200, last_opened_unix: 210 }, 100)).toBeNull();
    expect(docWord({ first_indexed_unix: 200 }, null)).toBeNull();
  });
});

describe("a day in words", () => {
  const now = at(2026, 12, 28, 9);
  it("counts calendar days, then gives the date, with the year when it is another one", () => {
    expect(plainDay(secs(at(2026, 12, 28, 1)), now)).toBe("today");
    expect(plainDay(secs(at(2026, 12, 27, 23)), now)).toBe("yesterday");
    expect(plainDay(secs(at(2026, 12, 25)), now)).toBe("3 days ago");
    expect(plainDay(secs(at(2026, 12, 21)), now)).toBe("21 December");
    expect(plainDay(secs(at(2025, 3, 12)), now)).toBe("12 March 2025");
    expect(plainDay(null, now)).toBe("");
  });
});

it("counts documents in words", () => {
  expect(documents(1)).toBe("1 document");
  expect(documents(0)).toBe("0 documents");
});
