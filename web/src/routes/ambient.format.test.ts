// PH2-TRIAGE-B - the ambient "while you were away" line is formatted dates, never raw unix seconds.
import { describe, expect, it } from "vitest";
import { formatSinceRange } from "./ambient";

// 2026-12-09 09:00 and 2026-12-09 17:30 local, built from local fields so the test is zone-proof.
const at = (y: number, mo: number, d: number, h: number, mi: number) => Math.floor(new Date(y, mo - 1, d, h, mi).getTime() / 1000);

describe("formatSinceRange", () => {
  it("never prints ten raw digits", () => {
    const out = formatSinceRange(at(2026, 12, 8, 9, 0), at(2026, 12, 9, 17, 30), "en-US");
    expect(out).not.toMatch(/\d{10}/);
    expect(out).toContain("→");
  });
  it("same day names the date once, then only the end time", () => {
    const out = formatSinceRange(at(2026, 12, 9, 9, 0), at(2026, 12, 9, 17, 30), "en-US");
    expect(out.match(/Dec/g)).toHaveLength(1);
    expect(out).toContain("5:30");
  });
  it("different days names both dates", () => {
    const out = formatSinceRange(at(2026, 12, 8, 9, 0), at(2026, 12, 9, 17, 30), "en-US");
    expect(out).toContain("Dec 8");
    expect(out).toContain("Dec 9");
  });
  it("equal endpoints collapse to one stamp", () => {
    const t = at(2026, 12, 9, 9, 0);
    const out = formatSinceRange(t, t, "en-US");
    expect(out).not.toContain("→");
  });
  it("zero endpoints read as open-ended, both zero as a dash", () => {
    const t = at(2026, 12, 9, 9, 0);
    expect(formatSinceRange(0, t, "en-US").startsWith("until ")).toBe(true);
    expect(formatSinceRange(t, 0, "en-US").startsWith("since ")).toBe(true);
    expect(formatSinceRange(0, 0, "en-US")).toBe("—");
  });
});
