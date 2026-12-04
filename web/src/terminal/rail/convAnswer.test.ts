import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { coversRange, fullAnswerOf, spanOf } from "./convAnswer";

const prose = (text: string): Item => ({ item: "Prose", text });
function turn(ordinal: number, role: "human" | "assistant", items: Item[], over: Partial<Turn> = {}): Turn {
  return { id: `t-${ordinal}`, ordinal, role, ts: null, sidechain: false, agent_id: null, items, raw_lines: [], ...over };
}

describe("spanOf", () => {
  it("ends one before the next anchor and is open-ended for the last row", () => {
    expect(spanOf(6, 9)).toEqual({ from: 6, to: 8 });
    expect(spanOf(15, null)).toEqual({ from: 15, to: null });
  });
});

describe("fullAnswerOf", () => {
  const think: Item = { item: "Thinking", empty: false, len: 3, text: "hmm" };
  const tool = { item: "ToolCall", name: "Bash" } as unknown as Item;

  it("the last prose wins over earlier prose, untruncated", () => {
    const long = "x".repeat(5000);
    const turns = [turn(3, "human", [prose("q")]), turn(4, "assistant", [prose("first")]), turn(5, "assistant", [tool, think, prose(long)])];
    expect(fullAnswerOf(turns, 3, 5)).toBe(long);
  });

  it("ignores user turns, sidechain turns, thinking and tool calls", () => {
    const turns = [
      turn(3, "human", [prose("the question")]),
      turn(4, "assistant", [prose("real answer")]),
      turn(5, "assistant", [prose("subagent chatter")], { sidechain: true, agent_id: "a1" }),
      turn(6, "assistant", [think, tool]),
    ];
    expect(fullAnswerOf(turns, 3, null)).toBe("real answer");
  });

  it("respects the span and is null with no assistant prose", () => {
    const turns = [turn(3, "human", [prose("q")]), turn(4, "assistant", [prose("a")]), turn(9, "assistant", [prose("next row")])];
    expect(fullAnswerOf(turns, 3, 8)).toBe("a");
    expect(fullAnswerOf([turn(3, "human", [prose("q")]), turn(4, "assistant", [tool])], 3, null)).toBeNull();
  });
});

describe("coversRange", () => {
  const turns = [turn(6, "human", [prose("q")], { id: "t-row" }), turn(7, "assistant", [prose("a")])];
  it("accepts a span that starts at the anchor", () => {
    expect(coversRange(turns, "t-row", 6)).toBe(true);
  });
  it("rejects a tail-degrade (first ordinal is not the row's) and an id mismatch", () => {
    expect(coversRange(turns, "t-row", 5)).toBe(false);
    expect(coversRange(turns, "t-other", 6)).toBe(false);
    expect(coversRange([], "t-row", 6)).toBe(false);
  });
});
