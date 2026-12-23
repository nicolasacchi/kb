import { describe, expect, it } from "vitest";
import {
  addChurn,
  cardFollowsState,
  cardNamesSlate,
  churnNamesArtifact,
  churnReachesFolder,
  churnReachesSearch,
  emptyChurn,
  isSessionLens,
  sameSession,
  showsRecallStats,
} from "./eventScope";

const churnOf = (...payloads: Array<Record<string, unknown>>) => {
  const churn = emptyChurn();
  for (const p of payloads) addChurn(churn, p, false);
  return churn;
};

describe("sameSession", () => {
  it.each([
    ["a", "a", true],
    ["a", "a-p02", true],
    ["a-p02", "a-p11", true],
    ["a", "ab", false],
    ["a-p02", "b-p02", false],
    ["a-page", "a", false],
    ["", "", false],
    [undefined, undefined, false],
  ])("%j and %j: %j", (a, b, want) => {
    expect(sameSession(a, b)).toBe(want);
    expect(sameSession(b, a)).toBe(want);
  });
});

describe("cards", () => {
  const q = (sid: string, data?: unknown) => ({ queryKey: ["sessions", "card", sid], state: { data } });

  it("a card with no data yet follows its own session only", () => {
    expect(cardFollowsState(q("a"), "a")).toBe(true);
    expect(cardFollowsState(q("a"), "b")).toBe(false);
    expect(cardFollowsState(q("a", null), "b")).toBe(false);
  });

  it("a card with no data yet may be on any slate", () => {
    expect(cardNamesSlate(q("a"), "demo")).toBe(true);
    expect(cardNamesSlate(q("a", { slate: { slug: "other" }, summary: {} }), "demo")).toBe(false);
  });
});

describe("churn", () => {
  it("an event that names nothing rules nothing out", () => {
    const churn = churnOf({ artifact_id: "a", path: "/r/x/a.html" }, { artifact_id: "b" });
    expect(churnNamesArtifact(churn, "z")).toBe(true);
    expect(churnReachesFolder(churn, "elsewhere")).toBe(true);
  });

  it("matches a source-relative path as well as an absolute one", () => {
    expect(churnReachesFolder(churnOf({ artifact_id: "a", path: "x/a.html" }), "x")).toBe(true);
    expect(churnReachesFolder(churnOf({ artifact_id: "a", path: "xx/a.html" }), "x")).toBe(false);
  });

  it("one ordinary document in a burst of transcripts reaches a fleet-wide search", () => {
    const key = ["search", JSON.stringify({ q: "x", scope: "all" })];
    const churn = emptyChurn();
    addChurn(churn, { artifact_id: "t", path: "/r/t.html" }, true);
    expect(churnReachesSearch(churn, "k", key)).toBe(false);
    addChurn(churn, { artifact_id: "d", path: "/r/d.html" }, false);
    expect(churnReachesSearch(churn, "k", key)).toBe(true);
  });

  it("a search key it cannot read is reached", () => {
    const churn = emptyChurn();
    expect(churnReachesSearch(churn, "k", ["search"])).toBe(true);
    expect(churnReachesSearch(churn, "k", ["search", "{not json"])).toBe(true);
  });

  it("an event without a corpus reaches every one-corpus search", () => {
    const key = ["search", JSON.stringify({ q: "x", scope: "one", kb: "k" })];
    expect(churnReachesSearch(emptyChurn(), "", key)).toBe(true);
    expect(churnReachesSearch(emptyChurn(), "other", key)).toBe(false);
  });
});

describe("memories keys", () => {
  it("tells the list, the session lens and the recall rails apart", () => {
    const list = ["memories", { scope: "all" }];
    const lens = ["memories", { scope: "all", sessionId: "a" }];
    const rail = ["memories", "rail", "all", ""];
    expect([list, lens, rail].map(showsRecallStats)).toEqual([true, false, false]);
    expect([list, lens, rail].map((k) => isSessionLens(k, "a-p02"))).toEqual([false, true, false]);
    expect(isSessionLens(lens, "b")).toBe(false);
    expect(isSessionLens(lens, null)).toBe(true);
  });
});
