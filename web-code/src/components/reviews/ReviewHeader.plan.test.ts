import { describe, expect, it } from "vitest";
import { roomHeaderPlan, type RoomHeaderInput } from "./reviewPhone";

const BASE: RoomHeaderInput = { state: "open", verdict: null, verdict_stale: false, pr_number: null };
const STALE: RoomHeaderInput = {
  ...BASE,
  verdict: { state: "approve", note: null, ps: 1 } as unknown as RoomHeaderInput["verdict"],
  verdict_stale: true,
};

describe("roomHeaderPlan", () => {
  it("renders no status line on a phone when there is no PR, no warning and no stale verdict", () => {
    const plan = roomHeaderPlan(true, BASE, false, 0, 2);
    expect(plan.statusLine).toBeNull();
    expect(plan.showPr).toBe(false);
    expect(plan.showWarnings).toBe(false);
    expect(plan.showStaleness).toBe(false);
  });

  it("collapses the PR chip, the base warnings and the staleness banner into ONE line", () => {
    const plan = roomHeaderPlan(true, { ...STALE, pr_number: 12 }, true, 2, 2);
    expect(plan.statusLine).toBe("PR #12 · 2 base warnings · verdict stale");
    expect([plan.showPr, plan.showWarnings, plan.showStaleness]).toEqual([true, true, true]);
  });

  it("names a single warning in the singular", () => {
    expect(roomHeaderPlan(true, BASE, false, 1, null).statusLine).toBe("1 base warning");
  });

  it("keeps the agent verdict card in the header on desktop only", () => {
    expect(roomHeaderPlan(false, BASE, true, 0, 1).agentVerdictInHeader).toBe(true);
    expect(roomHeaderPlan(true, BASE, true, 0, 1).agentVerdictInHeader).toBe(false);
    expect(roomHeaderPlan(false, BASE, false, 0, 1).agentVerdictInHeader).toBe(false);
  });

  it("never produces a status line on desktop (the desktop tree renders each part itself)", () => {
    const plan = roomHeaderPlan(false, { ...STALE, pr_number: 3 }, true, 4, 2);
    expect(plan.phone).toBe(false);
    expect(plan.statusLine).toBeNull();
    expect(plan.showPr).toBe(true);
  });
});
