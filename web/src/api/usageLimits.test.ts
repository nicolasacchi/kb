import { describe, expect, it } from "vitest";
import { decodeUsageLimits } from "./usageLimits";

const good = { window: "5h", label: "Five", shared: true, used_pct: 40, resets_at: 200, fetched_at: 100, source: "omp", status: "ok" };

describe("decodeUsageLimits", () => {
  it("keeps a whole reply as it is", () => {
    const reply = { checked_at: 100, reason: null, plans: [{ provider: "anthropic", account: null, windows: [good] }] };
    expect(decodeUsageLimits(reply)).toEqual(reply);
  });

  it("drops what it cannot show and keeps the rest", () => {
    const got = decodeUsageLimits({
      reason: "a-word-of-a-newer-daemon",
      plans: [
        { provider: "p", windows: [{ ...good, status: "melted" }, { ...good, used_pct: 140, resets_at: "soon" }, null] },
        { provider: "empty", windows: [] },
        { windows: [good] },
        7,
      ],
    });
    expect(got).toEqual({
      checked_at: null,
      reason: "failed",
      plans: [{ provider: "p", account: null, windows: [{ ...good, used_pct: null, resets_at: null }] }],
    });
  });

  it("is null for a body that is no reply", () => {
    for (const bad of [null, 7, [], {}, { terms: [] }, { plans: {} }]) expect(decodeUsageLimits(bad)).toBeNull();
  });
});
