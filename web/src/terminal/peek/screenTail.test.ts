// TERMUI — screenTail: what a pane's screen text becomes before the peek card shows it.
import { describe, expect, it } from "vitest";
import { screenTail } from "./screenTail";

describe("screenTail", () => {
  it("drops trailing blank lines and trailing whitespace, keeps leading indentation", () => {
    expect(screenTail("$ make   \r\n  ok  \n\n   \n\n")).toEqual(["$ make", "  ok"]);
  });

  it("an empty or all-blank screen has no lines", () => {
    expect(screenTail("")).toEqual([]);
    expect(screenTail("\n \n\t\n\r\n")).toEqual([]);
  });

  it("collapses three or more blank lines to one and keeps a shorter gap", () => {
    expect(screenTail("a\n\n\n\nb")).toEqual(["a", "", "b"]);
    expect(screenTail("a\n\n\n\n\n\n\nb")).toEqual(["a", "", "b"]);
    expect(screenTail("a\n\n\nb")).toEqual(["a", "", "", "b"]);
    expect(screenTail("a\n\nb")).toEqual(["a", "", "b"]);
  });

  it("whitespace-only lines count as blank when collapsing", () => {
    expect(screenTail("a\n  \n\t\n \r\nb")).toEqual(["a", "", "b"]);
  });

  it("keeps the LAST maxLines lines, counted after collapsing", () => {
    const text = Array.from({ length: 40 }, (_, i) => `line ${i}`).join("\n");
    const tail = screenTail(text);
    expect(tail).toHaveLength(16);
    expect(tail[0]).toBe("line 24");
    expect(tail[15]).toBe("line 39");
    // Ten blank lines collapse to one, so the gap costs one line of the three.
    expect(screenTail("a\n" + "\n".repeat(10) + "b\nc", 3)).toEqual(["", "b", "c"]);
    expect(screenTail("a\nb", 0)).toEqual([]);
  });

  it("clips by code point, never through a surrogate pair", () => {
    expect(screenTail("abcdef", 16, 4)).toEqual(["abcd"]);
    expect(screenTail("abcd", 16, 4)).toEqual(["abcd"]);
    // Each emoji is two UTF-16 units: three columns are three whole characters.
    expect(screenTail("\u{1F600}\u{1F601}\u{1F602}\u{1F603}", 16, 3)).toEqual(["\u{1F600}\u{1F601}\u{1F602}"]);
    expect(screenTail("a\u{1F600}b\u{1F601}", 16, 4)).toEqual(["a\u{1F600}b\u{1F601}"]);
  });

  it("strips C0 and C1 control characters and turns a tab into two spaces", () => {
    expect(screenTail("a\tb")).toEqual(["a  b"]);
    expect(screenTail("\u001b[31mred\u001b[0m\u0007 \u0000x\u007f\u009by")).toEqual(["[31mred[0m xy"]);
    // A carriage return anywhere in the line goes too.
    expect(screenTail("12%\r100% done\r\n")).toEqual(["12%100% done"]);
  });
});
