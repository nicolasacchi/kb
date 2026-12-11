import { describe, expect, it } from "vitest";
import { densityToggleTitle, patchsetChips } from "./roomDesk";

const ps = (n: number) => ({ ps_number: n });
const nums = (xs: { ps_number: number }[]) => xs.map((p) => p.ps_number);

describe("patchsetChips", () => {
  it("shows every patchset when there are at most max", () => {
    const r = patchsetChips([ps(1), ps(2), ps(3)], 3);
    expect(nums(r.shown)).toEqual([1, 2, 3]);
    expect(r.overflow).toEqual([]);
  });
  it("shows the last three and overflows the rest newest first", () => {
    const r = patchsetChips([1, 2, 3, 4, 5].map(ps), 3);
    expect(nums(r.shown)).toEqual([3, 4, 5]);
    expect(nums(r.overflow)).toEqual([2, 1]);
  });
  it("keeps an older active patchset visible in the oldest chip slot", () => {
    const r = patchsetChips([1, 2, 3, 4, 5].map(ps), 3, 1);
    expect(nums(r.shown)).toEqual([1, 4, 5]);
    expect(nums(r.overflow)).toEqual([3, 2]);
  });
  it("an active patchset already in the tail changes nothing", () => {
    const r = patchsetChips([1, 2, 3, 4, 5].map(ps), 3, 4);
    expect(nums(r.shown)).toEqual([3, 4, 5]);
  });
  it("compare mode shows all", () => {
    const r = patchsetChips([1, 2, 3, 4, 5].map(ps), 3, null, true);
    expect(nums(r.shown)).toEqual([1, 2, 3, 4, 5]);
    expect(r.overflow).toEqual([]);
  });
  it("is empty for no patchsets", () => {
    expect(patchsetChips([], 3)).toEqual({ shown: [], overflow: [] });
  });
});

describe("densityToggleTitle", () => {
  it("names the action, not the state", () => {
    expect(densityToggleTitle("comfortable")).toBe("Switch to compact (Space M)");
    expect(densityToggleTitle("compact")).toBe("Switch to comfortable (Space M)");
  });
});
