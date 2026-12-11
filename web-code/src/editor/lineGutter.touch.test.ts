import { describe, expect, it } from "vitest";
import { isTouchTap } from "./lineGutter";

describe("isTouchTap", () => {
  const start = { x: 10, y: 10, at: 1000 };
  it("accepts a short, near-stationary touch", () => {
    expect(isTouchTap(start, { x: 12, y: 11, at: 1120 })).toBe(true);
  });
  it("rejects a scroll (moved far)", () => {
    expect(isTouchTap(start, { x: 10, y: 60, at: 1120 })).toBe(false);
  });
  it("rejects a long press", () => {
    expect(isTouchTap(start, { x: 10, y: 10, at: 1900 })).toBe(false);
  });
});
