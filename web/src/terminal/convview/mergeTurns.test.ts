import { describe, expect, it } from "vitest";
import { mkTurn } from "./convTurnsFixture.testutil";
import {
  addWindow,
  heldCount,
  loadedFrom,
  mergeTurns,
  normalizeWindows,
  visibleTurnCount,
  windowOf,
  type ConvTurnsValue,
} from "./mergeTurns";

const range = (a: number, b: number) => Array.from({ length: b - a + 1 }, (_, i) => mkTurn(a + i));
const held = (a: number, b: number, total: number, gen = "g1"): ConvTurnsValue => ({
  total,
  captureGen: gen,
  windows: [windowOf(range(a, b))],
});

describe("mergeTurns", () => {
  it("first load: the tail is the only window", () => {
    const v = mergeTurns(undefined, { total: 10, captureGen: "g1", turns: range(6, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 6, to: 9 });
    expect(v).toMatchObject({ total: 10, captureGen: "g1" });
  });

  it("append: new tail extends and older windows are kept", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const v = mergeTurns(prev, { total: 12, captureGen: "g2", turns: range(8, 11) });
    expect(v.windows.map((w) => [w.from, w.to])).toEqual([
      [0, 3],
      [6, 11],
    ]);
    expect(v.windows[1].turns.map((t) => t.ordinal)).toEqual([6, 7, 8, 9, 10, 11]);
    expect(v.captureGen).toBe("g2");
    expect(v.total).toBe(12);
  });

  it("append bridging a held older window unions into one contiguous window", () => {
    const prev: ConvTurnsValue = { total: 10, captureGen: "g1", windows: [windowOf(range(4, 9))] };
    const v = mergeTurns(prev, { total: 10, captureGen: "g1", turns: range(0, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 0, to: 9 });
  });

  it("rewind: an overlapping ordinal with a different id drops the older windows", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const tail = range(6, 9).map((t, i) => (i === 2 ? { ...t, id: "t-rewound00000" } : t));
    const v = mergeTurns(prev, { total: 10, captureGen: "g2", turns: tail });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0].turns).toEqual(tail);
  });

  it("total shrink drops the older windows even when ids still match", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const v = mergeTurns(prev, { total: 8, captureGen: "g2", turns: range(6, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 6, to: 9 });
  });

  it("no overlap at all cannot be verified, so only the tail survives", () => {
    const v = mergeTurns(held(0, 9, 10), { total: 60, captureGen: "g2", turns: range(20, 59) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 20, to: 59 });
  });

  it("does not mutate its inputs", () => {
    const prev = held(0, 9, 10);
    const snap = JSON.stringify(prev);
    mergeTurns(prev, { total: 11, captureGen: "g2", turns: range(5, 10) });
    expect(JSON.stringify(prev)).toBe(snap);
  });
});

describe("window helpers", () => {
  it("normalizeWindows unions overlapping and adjacent ranges only", () => {
    const w = normalizeWindows([windowOf(range(10, 12)), windowOf(range(0, 3)), windowOf(range(4, 6))]);
    expect(w.map((x) => [x.from, x.to])).toEqual([
      [0, 6],
      [10, 12],
    ]);
  });

  it("addWindow keeps the REQUESTED bounds so an empty sparse range still advances the cursor", () => {
    const v = addWindow(held(80, 99, 100), [], { from: 40, to: 79 });
    expect(loadedFrom(v)).toBe(40);
    expect(v.windows).toHaveLength(1);
  });

  it("counts: visible excludes sidechain, held counts everything", () => {
    const v: ConvTurnsValue = {
      total: 4,
      captureGen: "g",
      windows: [windowOf([mkTurn(0), mkTurn(1, { sidechain: true }), mkTurn(2, { sidechain: true }), mkTurn(3)])],
    };
    expect(visibleTurnCount(v)).toBe(2);
    expect(heldCount(v)).toBe(4);
    expect(visibleTurnCount(undefined)).toBe(0);
    expect(loadedFrom(undefined)).toBeUndefined();
  });
});
