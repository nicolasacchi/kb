import { describe, expect, it } from "vitest";
import { clock, isQuiet, mayRing, setQuiet } from "./quietHours";

const night = { rev: 1, on: true, from: 23 * 60, to: 7 * 60, questions: false };
const at = (hours: number, minutes = 0): Date => new Date(2026, 11, 25, hours, minutes);

describe("isQuiet", () => {
  it.each([
    [22, 59, false],
    [23, 0, true],
    [0, 0, true],
    [6, 59, true],
    [7, 0, false],
  ])("over midnight, at %i:%i", (h, m, want) => {
    expect(isQuiet(night, at(h, m))).toBe(want);
    expect(isQuiet({ ...night, on: false }, at(h, m))).toBe(false);
  });

  it.each([
    [12, 59, false],
    [13, 0, true],
    [14, 29, true],
    [14, 30, false],
    [2, 0, false],
  ])("within a day, at %i:%i", (h, m, want) => {
    expect(isQuiet({ ...night, from: 13 * 60, to: 14 * 60 + 30 }, at(h, m))).toBe(want);
  });
});

it("before the hours are known everything rings", () => {
  setQuiet(null);
  expect(mayRing(false, at(3))).toBe(true);
});

it("a time is written with two digits each", () => {
  expect([0, 450, 1425].map(clock)).toEqual(["00:00", "07:30", "23:45"]);
});
