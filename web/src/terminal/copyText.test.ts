import { describe, expect, it } from "vitest";
import { cleanCopy } from "./copyText";

const text = (...lines: string[]): string => lines.join("\n");

describe("cleanCopy", () => {
  it("one line comes back as it is", () => {
    expect(cleanCopy("  cargo test  ", 4)).toBe("  cargo test  ");
    expect(cleanCopy("│ one │", 0)).toBe("│ one │");
    expect(cleanCopy("", 0)).toBe("");
  });

  it("takes the margin of an agent's answer, and the blanks behind each line", () => {
    expect(cleanCopy(text("  The fix is in place.   ", "  It has a test.", "    "), 0)).toBe(text("The fix is in place.", "It has a test.", ""));
  });

  it("code keeps its indentation inside the margin, tabs and empty lines stay", () => {
    expect(cleanCopy(text("  fn main() {", "      run();", "", "  \tdone();", "  }"), 0)).toBe(text("fn main() {", "    run();", "", "\tdone();", "}"));
  });

  it("a list keeps its shape", () => {
    expect(cleanCopy(text("  - one", "    more of one", "  - two"), 0)).toBe(text("- one", "  more of one", "- two"));
    expect(cleanCopy(text("● one", "  two"), 0)).toBe(text("● one", "  two"));
  });

  it("a diff keeps the blank of an unchanged line", () => {
    expect(cleanCopy(text("  - old", "  + new", "    same"), 0)).toBe(text("- old", "+ new", "  same"));
    expect(cleanCopy(text("-old", "+new", " same"), 0)).toBe(text("-old", "+new", " same"));
  });

  it("a first line that starts further in counts from its column", () => {
    // Behind the margin, at the first letter.
    expect(cleanCopy(text("if (a) {", "    b();", "  }"), 2)).toBe(text("if (a) {", "  b();", "}"));
    // In the middle of a line.
    expect(cleanCopy(text("place.", "  It has a test."), 20)).toBe(text("place.", "It has a test."));
    // Inside the margin: it gives only what it has.
    expect(cleanCopy(text(" a", "  b"), 1)).toBe(text("a", "b"));
  });

  it("a framed block loses its bars, each side by itself", () => {
    expect(cleanCopy(text("│ let a = 1; │", "│   a + 1    │", "│            │"), 0)).toBe(text("let a = 1;", "  a + 1", ""));
    expect(cleanCopy(text("  ┃ one", "  ┃", "  ┃   two"), 0)).toBe(text("one", "", "  two"));
    expect(cleanCopy(text("one ║", "two ║"), 0)).toBe(text("one", "two"));
  });

  it("the first line of a framed selection may start behind the bar, and its indentation still counts", () => {
    expect(cleanCopy(text("if (a) {", "│   b();", "│ }"), 2)).toBe(text("if (a) {", "  b();", "}"));
    // From column 0 there was a bar to select: none means no frame.
    expect(cleanCopy(text("title", "│ a", "│ b"), 0)).toBe(text("title", "│ a", "│ b"));
  });

  it("does not guess at a frame's corners, and takes one bar only", () => {
    const box = text("╭────╮", "│ hi │", "╰────╯");
    expect(cleanCopy(box, 0)).toBe(box);
    expect(cleanCopy(text("││ a", "││ b"), 0)).toBe(text("│ a", "│ b"));
  });

  it("ASCII pipes are Markdown and shell: they stay", () => {
    const table = text("| a | b |", "|---|---|", "| 1 | 2 |");
    expect(cleanCopy(table, 0)).toBe(table);
  });

  it("only blank lines, and the line ends of Windows", () => {
    expect(cleanCopy(text("   ", "  "), 0)).toBe(text("", ""));
    expect(cleanCopy("  a \r\n    b", 0)).toBe("a\r\n  b");
  });
});
