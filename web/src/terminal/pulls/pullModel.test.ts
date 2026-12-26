import { describe, expect, it } from "vitest";
import { mkLive } from "../hub/switchTestKit";
import type { HubRow } from "../hub/termHub";
import { mergeOffer, pullWords, restedSecs, shownPulls, toAsk, type MergeOffer, type PullView } from "./pullModel";
import { MAX_ASKED, type PullChecks, type PullStanding } from "./pullsApi";

const NOW = Date.parse("2026-12-25T12:00:00Z");
const checks = (passed: number, failed: number, running: number): PullChecks => ({ passed, failed, running, failed_names: [] });
const standing = (s: Partial<PullStanding>): PullStanding => ({
  repo: "acme/shop",
  number: 1,
  title: "Add it",
  state: "open",
  draft: false,
  updated_at: "2026-12-25T10:00:00Z",
  ...s,
});
const view = (number: number, s: Partial<PullStanding> | null): PullView => ({
  repo: "acme/shop",
  number,
  standing: s === null ? null : standing({ number, ...s }),
});
const numbers = (pulls: readonly { number: number }[]): number[] => pulls.map((p) => p.number);

describe("what can be asked of the agent", () => {
  it.each<[string, PullView, MergeOffer | null]>([
    ["checks run", view(1, { checks: checks(8, 0, 14) }), "green"],
    ["all passed", view(1, { checks: checks(22, 0, 0) }), "now"],
    ["it was told", { ...view(1, { checks: checks(22, 0, 0) }), asked: true }, "asked"],
    ["one failed", view(1, { checks: checks(8, 1, 0) }), null],
    ["no checks", view(1, { checks: checks(0, 0, 0) }), null],
    ["not known", view(1, {}), null],
    ["a draft", view(1, { draft: true, checks: checks(22, 0, 0) }), null],
    ["merged", { ...view(1, { state: "merged" }), asked: true }, null],
    ["nothing known", view(1, null), null],
  ])("%s", (_, pull, offer) => {
    expect(mergeOffer(pull, null)).toBe(offer);
    // How long the agent has rested matters only once it was told.
    if (pull.asked !== true) expect(mergeOffer(pull, 600)).toBe(offer);
  });

  it.each<[string, PullChecks | undefined, number | null, MergeOffer | null]>([
    ["a check failed", checks(8, 1, 0), 600, null],
    ["a check failed, others run", checks(8, 1, 3), null, null],
    ["checks run and it waits for them", checks(8, 0, 14), 600, "asked"],
    ["nothing known of the checks", undefined, 600, "asked"],
    ["all passed and it works", checks(22, 0, 0), null, "asked"],
    ["all passed just now", checks(22, 0, 0), 179, "asked"],
    ["all passed and nobody merges", checks(22, 0, 0), 180, "now"],
  ])("after it was told: %s", (_, c, rested, offer) => {
    expect(mergeOffer({ ...view(1, { checks: c }), asked: true }, rested)).toBe(offer);
  });

  it("an agent rests when its turn is over and nothing of its own runs", () => {
    const live = mkLive("s-1", { state: "waiting", since_unix: NOW / 1000 - 600 });
    const rested = (run: "idle" | "working" | "needs", background: number) =>
      restedSecs({ run, live, activity: { background } as HubRow["activity"] }, NOW);
    expect(rested("idle", 0)).toBe(600);
    expect(rested("idle", 1)).toBeNull();
    expect(rested("working", 0)).toBeNull();
    expect(rested("needs", 0)).toBeNull();
  });
});

describe("the words of a pull request", () => {
  it.each<[Partial<PullStanding>, string, string]>([
    [{ checks: checks(22, 0, 0) }, "all 22 checks passed", "good"],
    [{ checks: checks(1, 0, 0) }, "the check passed", "good"],
    [{ checks: checks(8, 0, 14) }, "8 of 22 checks done", "busy"],
    [{ checks: checks(19, 1, 2) }, "1 of 22 checks failed, 2 still running", "bad"],
    [{ checks: checks(0, 1, 0) }, "1 of 1 check failed", "bad"],
    [{ checks: checks(0, 0, 0) }, "no checks", "quiet"],
    [{}, "open", "quiet"],
    [{ draft: true, checks: checks(3, 0, 0) }, "draft, all 3 checks passed", "good"],
    [{ state: "merged", checks: checks(1, 1, 0) }, "merged", "quiet"],
    [{ state: "closed" }, "closed", "quiet"],
  ])("%j: %s", (s, words, tone) => {
    expect(pullWords(standing(s))).toEqual({ words, tone });
  });
});

describe("which ones are shown", () => {
  it("the open ones first, then what ended in the last day, the newest first", () => {
    const pulls = [
      view(1, { state: "merged", updated_at: "2026-12-24T11:00:00Z" }),
      view(2, { state: "open" }),
      view(3, { state: "merged", updated_at: "2026-12-24T13:00:00Z" }),
      view(4, { state: "open" }),
      view(5, { state: "closed" }),
      view(6, null),
    ];
    expect(numbers(shownPulls(pulls, NOW))).toEqual([4, 2, 5, 3]);
  });

  it("when nothing is known of any, the newest one", () => {
    expect(numbers(shownPulls([view(1, null), view(2, null)], NOW))).toEqual([2]);
    expect(shownPulls([view(1, { state: "merged", updated_at: "2026-12-01T00:00:00Z" })], NOW)).toEqual([]);
  });
});

describe("which ones are asked for", () => {
  it("the newest of each session before the older ones of any, each once", () => {
    const pull = (number: number, repo = "acme/shop") => ({ repo, number });
    const sessions = [
      { session: "a", pulls: [pull(1), pull(2), pull(3)] },
      { session: "b", pulls: [pull(9), pull(3, "Acme/Shop")] },
    ];
    expect(numbers(toAsk({ sessions }))).toEqual([3, 2, 9, 1]);
    expect(toAsk(undefined)).toEqual([]);
    const many = Array.from({ length: 80 }, (_, n) => pull(n + 1));
    const asked = numbers(toAsk({ sessions: [{ session: "a", pulls: many }, sessions[1]] }));
    expect(asked).toHaveLength(MAX_ASKED);
    expect(asked.slice(0, 3)).toEqual([80, 3, 79]);
  });
});
