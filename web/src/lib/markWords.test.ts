import { describe, expect, it } from "vitest";
import { marksIn } from "./markWords";

const marked = (text: string, words: string) => marksIn(text, words).marks.map(([a, b]) => text.slice(a, b));

describe("marksIn", () => {
  it("marks the phrase where it is written, whatever its capitals, accents and spaces", () => {
    expect(marked("The Café  Door is a café door.", "cafe door")).toEqual(["Café  Door", "café door"]);
    expect(marksIn("the café door", "CAFÉ DOOR").share).toBe(2);
    expect(marked("it\u2019s here", "it's")).toEqual(["it\u2019s"]);
    // An accent of its own character is inside the mark.
    expect(marked("a cafe\u0301 here", "cafe")).toEqual(["cafe\u0301"]);
  });

  it("without the phrase marks its words by their beginning, a very short one only whole", () => {
    expect(marked("doors in the hall, a cafe", "cafe door")).toEqual(["door", "cafe"]);
    expect(marked("into it, in", "in x")).toEqual(["in"]);
    expect(marksIn("only the door", "cafe door").share).toBe(0.5);
  });

  it("the beginning of a word goes before its middle", () => {
    expect(marked("rebuild the build", "build")).toEqual(["build"]);
    expect(marksIn("rebuild the build", "build").marks).toEqual([[12, 17]]);
  });

  it("marks nothing for no words, and words are never a pattern", () => {
    for (const none of ["", "  ", "absent"]) expect(marksIn("some text", none)).toEqual({ marks: [], share: 0 });
    expect(marked("a.b (c)", ".*")).toEqual([]);
    expect(marked("f(x) = 1", "f(x)")).toEqual(["f(x)"]);
  });
});
