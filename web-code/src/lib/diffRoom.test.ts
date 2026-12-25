import { describe, expect, it } from "vitest";
import { estimateDiffRows } from "./diffRoom";

describe("estimateDiffRows", () => {
  it("counts an added or deleted file as its lines plus one header", () => {
    expect(estimateDiffRows({ status: "A", additions: 120, deletions: 0 })).toBe(121);
    expect(estimateDiffRows({ status: "D", additions: 0, deletions: 40 })).toBe(41);
  });

  it("adds context for a changed file, more with a wider context", () => {
    const file = { status: "M", additions: 9, deletions: 0 };
    expect(estimateDiffRows(file)).toBe(9 + 3 * 7);
    expect(estimateDiffRows(file, 10)).toBeGreaterThan(estimateDiffRows(file));
  });

  it("keeps a pure rename to one row", () => {
    expect(estimateDiffRows({ status: "R100", additions: 0, deletions: 0 })).toBe(1);
  });
});
