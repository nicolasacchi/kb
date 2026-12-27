// The queue of heavy jobs in words, and what of a strange answer is kept.
import { describe, expect, it } from "vitest";
import type { TermTurn } from "../../api/generated/TermTurn";
import { canGoFirst, queueLine, stateWords, turnsByTerminal } from "./turnsModel";
import { decodeTurns } from "./turnsApi";

const NOW_S = 1_700_000_000;
const NOW = NOW_S * 1000;
const turn = (id: string, o: Partial<TermTurn> = {}): TermTurn => ({
  id,
  name: "cargo test",
  folder: "demo",
  term_id: null,
  state: "waiting",
  since_unix: NOW_S - 250,
  stopping: false,
  ...o,
});

describe("the queue in words", () => {
  it("says what runs, for how long, and how many wait", () => {
    const running = turn("a", { state: "running" });
    expect(queueLine([running], NOW)).toBe("cargo test (demo) runs, 4 min.");
    expect(queueLine([running, turn("b")], NOW)).toBe("cargo test (demo) runs, 4 min. 1 waits.");
    expect(queueLine([running, turn("b", { state: "running" }), turn("c"), turn("d")], NOW)).toBe(
      "cargo test (demo) and 1 more run. 2 wait.",
    );
    expect(queueLine([turn("b"), turn("c")], NOW)).toBe("2 wait.");
  });

  it("never counts seconds, nor backwards when the clocks differ", () => {
    for (const since_unix of [NOW_S - 59, NOW_S, NOW_S + 20]) {
      expect(stateWords(turn("a", { since_unix }), NOW)).toBe("waits, less than a minute");
    }
    expect(stateWords(turn("a", { stopping: true }), NOW)).toBe("is being ended");
  });

  it("offers Go first only to one that waits behind another", () => {
    const [a, b, c] = [turn("a", { state: "running" }), turn("b"), turn("c")];
    expect([a, b, c].map((t) => canGoFirst(t, [a, b, c]))).toEqual([false, false, true]);
    // The one before it is leaving: it is next already.
    expect(canGoFirst(c, [a, { ...b, stopping: true }, c])).toBe(false);
  });

  it("marks a terminal once, by its job that runs", () => {
    const of = turnsByTerminal([turn("a", { state: "running", term_id: "t1" }), turn("b", { term_id: "t1" }), turn("c", { term_id: "t2" }), turn("d")]);
    expect([...of]).toEqual([
      ["t1", "running"],
      ["t2", "waiting"],
    ]);
  });
});

describe("decodeTurns", () => {
  it("keeps the jobs it can read and refuses what is no queue", () => {
    const row = turn("a", { term_id: "t1" });
    expect(decodeTurns({ turns: [row, { id: "b" }, null], future: 1 })).toEqual({ turns: [row] });
    expect(decodeTurns({ turns: [{ ...row, state: "later" }] })?.turns[0].state).toBe("waiting");
    for (const bad of [null, 7, [], {}, { terms: [] }]) expect(decodeTurns(bad)).toBeNull();
  });
});
