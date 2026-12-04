import { QueryClient } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../../api/sessions";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { answerKey, coversRange, fullAnswerOf, makeCopyAnswer, spanOf } from "./convAnswer";
import type { ConvRow } from "../../api/generated/ConvRow";

vi.mock("../../api/sessions", () => ({ fetchConvRowEnd: vi.fn(), fetchTurnSpan: vi.fn() }));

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

describe("makeCopyAnswer", () => {
  const row = { n: 6, id: "t-row" } as unknown as ConvRow;
  const good = [turn(6, "human", [prose("q")], { id: "t-row" }), turn(7, "assistant", [prose("full answer")])];
  const end = vi.mocked(api.fetchConvRowEnd);
  const span = vi.mocked(api.fetchTurnSpan);
  let qc: QueryClient;
  beforeEach(() => {
    end.mockReset();
    span.mockReset();
    qc = new QueryClient();
    end.mockResolvedValue({ kind: "ok", firstId: "t-row", nextN: 9 });
    span.mockResolvedValue({ kind: "ok", turns: good });
  });

  it("returns the full text, asks 6..8, and refetches every call (staleTime 0) under the key", async () => {
    const copy = makeCopyAnswer(qc, "sid");
    expect(await copy(row)).toEqual({ kind: "ok", text: "full answer" });
    expect(span.mock.calls[0]?.[1]).toMatchObject({ from: 6, to: 8 });
    expect(qc.getQueryData(answerKey("sid", "t-row"))).toEqual({ kind: "ok", text: "full answer" });
    await copy(row);
    expect(end).toHaveBeenCalledTimes(2);
    expect(span).toHaveBeenCalledTimes(2);
    expect(answerKey("sid", "t-row")).toEqual(["sessions", "conversation", "sid", "answer", "t-row"]);
  });

  it("a changed first id is none and never fetches the span", async () => {
    end.mockResolvedValue({ kind: "ok", firstId: "t-other", nextN: 9 });
    expect(await makeCopyAnswer(qc, "sid")(row)).toEqual({ kind: "none" });
    expect(span).not.toHaveBeenCalled();
  });

  it("a tail-degraded span, a span without prose and an empty text are none", async () => {
    span.mockResolvedValue({ kind: "ok", turns: [turn(2, "human", [prose("q")], { id: "t-row" })] });
    expect(await makeCopyAnswer(qc, "sid")(row)).toEqual({ kind: "none" });
    span.mockResolvedValue({ kind: "ok", turns: [good[0]!, turn(7, "assistant", [])] });
    expect(await makeCopyAnswer(qc, "sid")(row)).toEqual({ kind: "none" });
    span.mockResolvedValue({ kind: "ok", turns: [good[0]!, turn(7, "assistant", [prose("")])] });
    expect(await makeCopyAnswer(qc, "sid")(row)).toEqual({ kind: "none" });
  });

  it("404 is none; a 500 rejects without retry", async () => {
    span.mockResolvedValue({ kind: "none" });
    expect(await makeCopyAnswer(qc, "sid")(row)).toEqual({ kind: "none" });
    span.mockRejectedValue(new Error("turn span fetch failed: 500"));
    await expect(makeCopyAnswer(qc, "sid")(row)).rejects.toThrow("500");
    expect(span).toHaveBeenCalledTimes(2);
  });
});
