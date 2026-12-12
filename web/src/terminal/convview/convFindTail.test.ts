import { describe, expect, it } from "vitest";
import { coverageCaption } from "./convFind";

describe("coverageCaption with live turns", () => {
  it("is today's text without live turns", () => {
    expect(coverageCaption(10, 40)).toBe("Tool output and other text (10 of 40 turns loaded)");
    expect(coverageCaption(10, 40, 0)).toBe("Tool output and other text (10 of 40 turns loaded)");
  });

  it("counts the live turns in both numbers and says so", () => {
    expect(coverageCaption(10, 40, 2)).toBe("Tool output and other text (12 of 42 turns loaded, includes 2 live turns)");
    expect(coverageCaption(40, 40, 1)).toBe("Tool output and other text (41 of 41 turns loaded, includes 1 live turn)");
  });
});
