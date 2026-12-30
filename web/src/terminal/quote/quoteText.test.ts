// @vitest-environment jsdom
// QUOTE - the form of a quote, and the terminal's broken lines joined again.
import { describe, expect, it } from "vitest";
import { joinBroken } from "./joinLines";
import { NOTHING_TO_PUT, NOTHING_TO_QUOTE, ONE_LINE_ONLY, planQuote, planWhole, QUOTE_MAX_CHARS, quoteRefusal, tidyQuote, TOO_LONG_TO_PUT, TOO_LONG_TO_QUOTE, type QuoteAt } from "./quoteText";
import { screenText } from "./TermQuote";

const at = (over: Partial<QuoteAt> = {}): QuoteAt => ({ harness: "claude", brackets: true, lead: false, touches: false, ...over });
const pastes = (text: string, over: Partial<QuoteAt> = {}): string[] => {
  const plan = planQuote(text, at(over));
  if ("refused" in plan) throw new Error(plan.refused);
  return plan.pastes;
};

describe.each(["claude", "omp"])("a quote for %s", (harness) => {
  it("a short line stands in quotes with a space behind it", () => {
    expect(pastes("  use the cache \n", { harness })).toEqual(['"use the cache" ']);
  });

  it("a line with double quotes, a long one and several lines begin with > and end with an empty line", () => {
    expect(pastes('say "hi"', { harness })).toEqual(['> say "hi"\n\n']);
    expect(pastes("x".repeat(201), { harness })).toEqual([`> ${"x".repeat(201)}\n\n`]);
    expect(pastes("a\n\n    b", { harness })).toEqual(["> a\n> \n>     b\n\n"]);
  });

  it("behind text it begins on a new line, in the same paste", () => {
    expect(pastes("one", { harness, lead: true })).toEqual(['\n"one" ']);
    expect(pastes("a\nb", { harness, lead: true })).toEqual(["\n> a\n> b\n\n"]);
  });

  it("is refused when it is too long or empty", () => {
    expect(planQuote("x".repeat(QUOTE_MAX_CHARS + 1), at({ harness }))).toEqual({ refused: TOO_LONG_TO_QUOTE });
    expect(planQuote(" \n\u0007", at({ harness }))).toEqual({ refused: NOTHING_TO_QUOTE });
  });

  it("no paste has a control character or more than the server takes", () => {
    const long = Array.from({ length: 900 }, () => "\u65e5".repeat(20)).join("\n");
    for (const p of pastes(long, { harness })) {
      expect(new TextEncoder().encode(p).length).toBeLessThan(32 * 1024);
      // eslint-disable-next-line no-control-regex
      expect(p).not.toMatch(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/);
    }
  });
});

it("omp gets pastes of at most 90 lines, Claude one; only the last has the empty line", () => {
  const text = Array.from({ length: 98 }, (_, i) => `l${i}`).join("\n");
  expect(pastes(text)).toHaveLength(1);
  const two = pastes(text, { harness: "omp", lead: true });
  expect(two.map((p) => p.split("\n").filter((l) => l.startsWith(">")).length)).toEqual([90, 8]);
  expect(two[0].endsWith("> l89\n")).toBe(true);
  expect(two[1].startsWith("> l90\n")).toBe(true);
  expect(two[1].endsWith("> l97\n\n")).toBe(true);
});

it("a shell, and a program that has not asked for bracketed paste, get one line or nothing", () => {
  for (const over of [{ harness: "shell" }, { harness: "zsh" }, { brackets: false }, { harness: "codex", brackets: null }]) {
    expect(pastes("a\n  b", over)).toEqual(['"a b" ']);
    expect(pastes("ls", { ...over, lead: true, touches: true })).toEqual([' "ls" ']);
    expect(planQuote('a "b"', at(over))).toEqual({ refused: ONE_LINE_ONLY });
    expect(planQuote("x\n".repeat(150), at(over))).toEqual({ refused: ONE_LINE_ONLY });
  }
  expect(pastes("a\nb", { harness: "codex" })).toEqual(["> a\n> b\n\n"]);
  expect(quoteRefusal('a "b"', "shell", true)).toBe(ONE_LINE_ONLY);
  expect(quoteRefusal('a "b"', "omp", null)).toBeNull();
});

it("tidyQuote: colours, tabs, returns and blanks at the end", () => {
  expect(tidyQuote("\n\u001b[31mred\u001b[0m  \r\n\tx\u00a0y\r\n\n")).toBe("red\n    x y");
});

describe("a selection of the screen", () => {
  it("joins prose that was broken at the edge, and drops the margin and Claude's dot", () => {
    const raw = "● The quick brown fox jumps over the lazy\n  dog and then it goes home again.\n\n  Second paragraph is here.";
    expect(screenText(raw, 46, 0)).toBe("The quick brown fox jumps over the lazy dog and then it goes home again.\n\nSecond paragraph is here.");
    expect(screenText(raw.slice(6), 46, 6)).toBe("quick brown fox jumps over the lazy dog and then it goes home again.\n\nSecond paragraph is here.");
  });

  it("omp's own copy has a margin on every line but the first", () => {
    expect(screenText("quick brown fox jumps over the lazy\n dog and then it goes home again.", 40, 1)).toBe(
      "quick brown fox jumps over the lazy dog and then it goes home again.",
    );
  });

  it("a list item is joined, the next one is not", () => {
    expect(screenText("  - item one is long enough to be broken\n    here at the edge\n  - item two", 42, 0)).toBe(
      "- item one is long enough to be broken here at the edge\n- item two",
    );
  });

  it("a line longer than the grid was joined already: the next one is a line of its own", () => {
    const wide = `${"word ".repeat(12)}end`;
    expect(screenText(`${wide}\nNext line`, 40, 0)).toBe(`${wide}\nNext line`);
  });

  it("code, tables and short lines stay as they are", () => {
    const code = "const a = 1;\nconst bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb = 2;\nfoo();";
    expect(joinBroken(code, code, 42, 0)).toBe(code);
    const table = "| aaaaaaaaaaaaaaaaaa | bbbbbbbbbbbbbbbb |\n| c | d |";
    expect(joinBroken(table, table, 42, 0)).toBe(table);
    expect(joinBroken("short\nother", "short\nother", 80, 0)).toBe("short\nother");
    const fenced = "```\nword word word word word word word word\nword\n```";
    expect(joinBroken(fenced, fenced, 42, 0)).toBe(fenced);
  });
});

describe("a message put back on the prompt as it was (WAYS-BUTTON)", () => {
  const whole = (text: string, over: Partial<QuoteAt> = {}): unknown => planWhole(text, at(over));

  it.each(["claude", "omp"])("every line of it, with no mark around it, for %s", (harness) => {
    expect(whole("Make it blue\n\n  and \"wide\"", { harness })).toEqual({ pastes: ['Make it blue\n\n  and "wide"'] });
    expect(whole("one", { harness, lead: true })).toEqual({ pastes: ["\none"] });
  });

  it("a long one for omp goes in parts that are together the same text", () => {
    const text = Array.from({ length: 200 }, (_, i) => `l${i}`).join("\n");
    const plan = planWhole(text, at({ harness: "omp" }));
    if ("refused" in plan) throw new Error(plan.refused);
    expect(plan.pastes.length).toBeGreaterThan(1);
    expect(plan.pastes.join("")).toBe(text);
  });

  it("is refused when it is empty, too long, or would run in a shell", () => {
    expect(whole(" \n")).toEqual({ refused: NOTHING_TO_PUT });
    expect(whole("x".repeat(QUOTE_MAX_CHARS + 1))).toEqual({ refused: TOO_LONG_TO_PUT });
    expect(whole("a\nb", { harness: "shell" })).toEqual({ refused: ONE_LINE_ONLY });
  });
});
