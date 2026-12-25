import { describe, expect, it } from "vitest";
import { tellApart } from "./tellApart";

const LONG = "Read the plan first, then do the task completely in ";

describe("tellApart", () => {
  it("says nothing for names that already differ in what is shown", () => {
    expect(tellApart([{ name: "Fix login", hints: ["web"] }, { name: "Fix logout", hints: ["api"] }])).toEqual([null, null]);
    expect(tellApart([])).toEqual([]);
  });

  it("names that differ only past the shown part get their first hint", () => {
    const items = [
      { name: `${LONG}one`, hints: ["web", "main"] },
      { name: `${LONG}two`, hints: ["api", "main"] },
      { name: "Something else", hints: ["web"] },
    ];
    expect(tellApart(items)).toEqual(["web", "api", null]);
    // With room for the whole name there is nothing left to tell.
    expect(tellApart(items, 80)).toEqual([null, null, null]);
  });

  it("skips a hint that another item with the same start has too, at any place in its list", () => {
    expect(
      tellApart([
        { name: "Same", hints: ["web", "main"] },
        { name: "Same", hints: ["web", "fix-1"] },
        { name: "Same", hints: ["fix-1", "10:42"] },
      ]),
    ).toEqual(["main", null, "10:42"]);
  });

  it("a hint shared with an item of ANOTHER start still tells", () => {
    expect(
      tellApart([
        { name: "Same", hints: ["web"] },
        { name: "Same", hints: ["api"] },
        { name: "Other", hints: ["web"] },
      ]),
    ).toEqual(["web", "api", null]);
  });

  it("skips empty hints and returns null when none is left", () => {
    expect(
      tellApart([
        { name: "Same", hints: [null, undefined, "  ", "web"] },
        { name: "Same", hints: [] },
      ]),
    ).toEqual(["web", null]);
  });

  it("an item that repeats a hint does not hide it from itself", () => {
    expect(tellApart([{ name: "Same", hints: ["web", "web"] }, { name: "Same", hints: ["api"] }])).toEqual(["web", "api"]);
  });

  it("compares what the page draws: spaces collapse, and a character is never cut in half", () => {
    expect(tellApart([{ name: "Fix  login ", hints: ["a"] }, { name: "Fix login", hints: ["b"] }])).toEqual(["a", "b"]);
    // The second character differs: at one shown they are alike, at two they are not.
    const pair = [{ name: "\u{1F680}\u{1F680}", hints: ["a"] }, { name: "\u{1F680}\u{1F681}", hints: ["b"] }];
    expect(tellApart(pair, 1)).toEqual(["a", "b"]);
    expect(tellApart(pair, 2)).toEqual([null, null]);
  });
});
