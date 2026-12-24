// The hand-written number text against `Intl`, which it stands in for.
import { describe, expect, it } from "vitest";
import { compactNumber, groupedNumber } from "./numberText";

/** Every digit length up to trillions, with the values around a unit and a rounding edge. */
const WHOLE: number[] = [0, 1, 12];
for (let p = 100; p <= 1e14; p *= 10) {
  WHOLE.push(p - 1, p, p + 1, p * 1.05, p * 1.15, p * 1.25, p * 2.4, p * 9.94, p * 9.95, p * 9.995, p * 9.9999);
}
const ints = WHOLE.map(Math.round);

describe("number text", () => {
  it("groups as Intl does", () => {
    const intl = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
    for (const n of [...ints, 0.5, 12.34, 1234.5, 1234.567, -1234.5]) expect(groupedNumber(n)).toBe(intl.format(n));
    expect(groupedNumber(1_234_567.891)).toBe("1,234,567.89");
  });

  it("shortens as Intl does, the round-up into the next unit included", () => {
    const intl = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
    for (const n of ints) expect(compactNumber(n), String(n)).toBe(intl.format(n));
    expect(compactNumber(12_345)).toBe("12.3K");
    expect(compactNumber(999_950)).toBe("1M");
  });
});
