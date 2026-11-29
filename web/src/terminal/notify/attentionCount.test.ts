import { describe, expect, it } from "vitest";
import { attentionTotal, finishedUnseenCount } from "./attentionCount";

describe("attentionTotal", () => {
  it("blocked live rows plus finished-unseen terminals", () => {
    expect(attentionTotal(2, { a: { asks: false, finishedUnseen: true }, b: { asks: false, finishedUnseen: true } })).toBe(4);
  });
  it("a terminal that asks is not added again", () => {
    expect(attentionTotal(1, { a: { asks: true, finishedUnseen: true } })).toBe(1);
    expect(finishedUnseenCount({ a: { asks: true, finishedUnseen: true } })).toBe(0);
  });
  it("ask-only marks add nothing; empty marks keep the blocked count; junk is clamped", () => {
    expect(attentionTotal(0, { a: { asks: true, finishedUnseen: false } })).toBe(0);
    expect(attentionTotal(3, {})).toBe(3);
    expect(attentionTotal(Number.NaN, {})).toBe(0);
    expect(attentionTotal(-2, {})).toBe(0);
  });
});
