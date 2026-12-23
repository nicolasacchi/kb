// TERMUI — the mini rail's facts: each one present exactly when the daemon reported it.
import { describe, expect, it } from "vitest";
import type { RunState, TermActivity } from "../../hub/runState";
import { miniModel } from "./miniModel";

function row(run: RunState, a: Partial<TermActivity> = {}): { run: RunState; activity: TermActivity } {
  return {
    run,
    activity: {
      run,
      headline: "Working",
      source: "state",
      since: null,
      tool: null,
      model: null,
      branch: null,
      contextPct: null,
      costUsd: null,
      background: 0,
      exitCode: null,
      ...a,
    },
  };
}

describe("miniModel", () => {
  it("says nothing for a terminal that is not in the list", () => {
    expect(miniModel(undefined)).toBeNull();
  });

  it("a bare row is the state word alone: no context, cost or background block", () => {
    expect(miniModel(row("idle"))).toEqual({
      state: { run: "idle", word: "idle", since: null, needs: false },
      context: null,
      cost: null,
      background: null,
    });
  });

  it("words every run state and carries the time it began", () => {
    const words = (["needs", "working", "stalled", "idle", "starting", "ended"] as const).map((r) => miniModel(row(r))?.state.word);
    expect(words).toEqual(["needs you", "working", "stalled", "idle", "starting", "ended"]);
    expect(miniModel(row("working", { since: 1700 }))?.state.since).toBe(1700);
    // An unknown start is not an age of fifty years.
    expect(miniModel(row("working", { since: 0 }))?.state.since).toBeNull();
  });

  it("only a blocked terminal is the jump to the request", () => {
    expect(miniModel(row("needs", { since: 900 }))?.state).toEqual({ run: "needs", word: "needs you", since: 900, needs: true });
    for (const r of ["working", "stalled", "idle", "starting", "ended"] as const) {
      expect(miniModel(row(r))?.state.needs, r).toBe(false);
    }
  });

  it("context is a whole percent with its name, toned by how full the window is", () => {
    expect(miniModel(row("working", { contextPct: 41.6 }))?.context).toEqual({ pct: 42, label: "Context 42%", tone: "accent" });
    expect(miniModel(row("working", { contextPct: 75 }))?.context?.tone).toBe("warn");
    expect(miniModel(row("working", { contextPct: 96 }))?.context?.tone).toBe("err");
    // An empty window is still a reading; out-of-range ones are clamped; a non-number is no reading.
    expect(miniModel(row("working", { contextPct: 0 }))?.context?.label).toBe("Context 0%");
    expect(miniModel(row("working", { contextPct: 140 }))?.context?.pct).toBe(100);
    expect(miniModel(row("working", { contextPct: -3 }))?.context?.pct).toBe(0);
    expect(miniModel(row("working", { contextPct: Number.NaN }))?.context).toBeNull();
  });

  it("cost is dollars and cents, shortened only when it would not fit, and always exact in its name", () => {
    expect(miniModel(row("idle", { costUsd: 1.234 }))?.cost).toEqual({ text: "$1.23", label: "Cost $1.23" });
    expect(miniModel(row("idle", { costUsd: 0 }))?.cost).toEqual({ text: "$0.00", label: "Cost $0.00" });
    expect(miniModel(row("idle", { costUsd: 99.99 }))?.cost?.text).toBe("$99.99");
    expect(miniModel(row("idle", { costUsd: 123.45 }))?.cost).toEqual({ text: "$123", label: "Cost $123.45" });
    expect(miniModel(row("idle", { costUsd: 1234.5 }))?.cost).toEqual({ text: "$1.2k", label: "Cost $1234.50" });
    expect(miniModel(row("idle", { costUsd: 12_600 }))?.cost?.text).toBe("$13k");
    expect(miniModel(row("idle", { costUsd: -1 }))?.cost).toBeNull();
    expect(miniModel(row("idle", { costUsd: Number.POSITIVE_INFINITY }))?.cost).toBeNull();
  });

  it("background work is counted in words, singular and plural, and absent at zero", () => {
    expect(miniModel(row("idle", { background: 1 }))?.background).toEqual({ count: 1, label: "1 background task" });
    expect(miniModel(row("idle", { background: 3 }))?.background).toEqual({ count: 3, label: "3 background tasks" });
    expect(miniModel(row("idle", { background: 0 }))?.background).toBeNull();
    expect(miniModel(row("idle", { background: -2 }))?.background).toBeNull();
  });
});
