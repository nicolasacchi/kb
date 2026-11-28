// The terminal id grammar: one id grammar (the same one every kb surface accepts).
import { describe, expect, it } from "vitest";
import { openTermParam } from "./termId";

describe("terminal id grammar", () => {
  it.each([
    ["abc123", "abc123"],
    ["a", "a"],
    ["z".repeat(32), "z".repeat(32)],
    ["t-e2e", "t-e2e"],
  ])("%s is an open terminal id", (v, want) => {
    expect(openTermParam(v)).toBe(want);
  });
  it.each([null, "", "ABC", "-a", "a_b", "a/b", "a b", "a".repeat(33), "../x"])("%s opens nothing", (v) => {
    expect(openTermParam(v)).toBeNull();
  });
});
