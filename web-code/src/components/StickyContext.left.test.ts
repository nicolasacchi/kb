import { describe, expect, it } from "vitest";
import { STICKY_LEFT_FALLBACK, stickyCap, stickyLeft } from "./StickyContext";

// PH2-CREAD-B - the sticky stack's left offset follows the measured gutter column.
describe("stickyLeft", () => {
  it("uses the measured gutter width", () => {
    expect(stickyLeft(118)).toBe(118);
    expect(stickyLeft(97.6)).toBe(98);
  });
  it("falls back to the historical 72 px when nothing is measurable", () => {
    expect(STICKY_LEFT_FALLBACK).toBe(72);
    expect(stickyLeft(null)).toBe(72);
    expect(stickyLeft(undefined)).toBe(72);
    expect(stickyLeft(Number.NaN)).toBe(72);
    expect(stickyLeft(Number.POSITIVE_INFINITY)).toBe(72);
  });
  it("is never negative", () => {
    expect(stickyLeft(-5)).toBe(0);
  });
});

describe("stickyCap", () => {
  it("keeps four rows on desktop and two on a phone (rows are 44 px there)", () => {
    expect(stickyCap(false)).toBe(4);
    expect(stickyCap(true)).toBe(2);
  });
});
