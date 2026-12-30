// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { __resetLater, isPutOff, LATER_DAYS, LATER_KEY, MAX_LATER, putOff } from "./memoryLater";
import { installMemStorage } from "./memStorage.testutil";

const NOW = 1_700_000_000_000;
const DAY = 86_400_000;
type Stored = { key: string; until: number }[];
const stored = (): Stored => JSON.parse(localStorage.getItem(LATER_KEY) ?? "[]") as Stored;

beforeEach(() => {
  installMemStorage();
  __resetLater();
});

describe("a question put off", () => {
  it("stays away for 30 days and then comes back", () => {
    putOff("duplicate:mem:a:mem:b", NOW);
    expect(isPutOff(stored(), "duplicate:mem:a:mem:b", NOW + (LATER_DAYS - 1) * DAY)).toBe(true);
    expect(isPutOff(stored(), "duplicate:mem:a:mem:b", NOW + LATER_DAYS * DAY)).toBe(false);
    expect(isPutOff(stored(), "duplicate:mem:a:mem:c", NOW)).toBe(false);
  });

  it("is kept once, drops the ones that are over, and never grows past its bound", () => {
    putOff("old", NOW - 40 * DAY);
    for (let i = 0; i < MAX_LATER + 5; i++) putOff(`q${i}`, NOW);
    putOff("q10", NOW + 1);
    expect(stored()).toHaveLength(MAX_LATER);
    expect(stored().filter((e) => e.key === "q10")).toHaveLength(1);
    expect(stored().some((e) => e.key === "old" || e.key === "q0")).toBe(false);
  });

  it("reads a broken storage as nothing put off", () => {
    localStorage.setItem(LATER_KEY, '[{"key":1},null,{"key":"x","until":"soon"}]');
    __resetLater();
    putOff("y", NOW);
    expect(stored().map((e) => e.key)).toEqual(["y"]);
  });
});
