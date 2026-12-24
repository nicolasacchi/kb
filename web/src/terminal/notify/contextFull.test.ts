import { describe, expect, it } from "vitest";
import {
  CONTEXT_LIMIT_KEY,
  contextStep,
  getContextLimit,
  setContextLimit,
  type ContextLimit,
  type ContextReading,
} from "./contextFull";

const at = (pct: number | null, sid = "s1"): ContextReading => ({ sid, termId: `t-${sid}`, title: sid, project: "p", pct });

/** The readings at which session `s1` is named, one reading per step. */
function named(pcts: readonly (number | null)[], limit: ContextLimit = 80): number[] {
  let told: ReadonlySet<string> | null = null;
  const out: number[] = [];
  pcts.forEach((pct, i) => {
    const r = contextStep(told, [at(pct)], limit);
    told = r.told;
    if (r.full.length > 0) out.push(i);
  });
  return out;
}

describe("contextStep", () => {
  it.each<[string, (number | null)[], ContextLimit, number[]]>([
    ["names a session once when it reaches the limit", [60, 79, 80, 85, 99], 80, [2]],
    ["what is over the limit when the page opens is no news", [90, 95], 80, []],
    ["a small dip does not name it twice", [70, 81, 79, 71, 82], 80, [1]],
    ["after a compaction it is named again", [70, 81, 20, 83], 80, [1, 3]],
    ["one that was full at the start is named after a compaction", [90, 20, 83], 80, [2]],
    ["a reading that is missing changes nothing", [70, 81, null, 82], 80, [1]],
    ["the first number of a session that reported none yet", [null, 85], 80, [1]],
    ["off names nobody", [10, 99], "off", []],
  ])("%s", (_what, pcts, limit, want) => {
    expect(named(pcts, limit)).toEqual(want);
  });

  it("a session that was over a higher limit is not named for a lower one it is over already", () => {
    const first = contextStep(new Set(["s1"]), [at(95)], 90);
    expect(contextStep(first.told, [at(95)], 70).full).toEqual([]);
  });

  it("names every session that got there, and only those", () => {
    const r = contextStep(new Set(), [at(85, "a"), at(10, "b"), at(91, "c")], 80);
    expect(r.full.map((x) => x.sid)).toEqual(["a", "c"]);
  });
});

describe("the stored limit", () => {
  const store = (raw: string | null) => {
    const m = new Map<string, string>(raw === null ? [] : [[CONTEXT_LIMIT_KEY, raw]]);
    return {
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    };
  };

  it.each([
    [null, 80],
    ["70", 70],
    ["90", 90],
    ["off", "off"],
    ["12", 80],
    ["", 80],
  ])("%j reads as %j", (raw, want) => {
    expect(getContextLimit(store(raw))).toBe(want);
  });

  it("is read back as it was set", () => {
    const s = store(null);
    for (const limit of ["off", 90, 80, 70] as const) {
      setContextLimit(limit, s);
      expect(getContextLimit(s)).toBe(limit);
    }
  });

  it("a storage that throws leaves the default", () => {
    const broken = {
      getItem: () => {
        throw new Error("no");
      },
      setItem: () => {
        throw new Error("no");
      },
      removeItem: () => {
        throw new Error("no");
      },
    };
    expect(() => setContextLimit("off", broken)).not.toThrow();
    expect(getContextLimit(broken)).toBe(80);
  });
});
