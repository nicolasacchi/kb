import { describe, expect, it } from "vitest";
import { paneHeaderPlan } from "./readerPhone";

describe("paneHeaderPlan", () => {
  it("phone pane 1: burger first, tools last, one row, no top row, no ref picker", () => {
    const p = paneHeaderPlan(true, 1, true);
    expect(p.items[0]).toBe("burger");
    expect(p.items[p.items.length - 1]).toBe("tools");
    expect(p.items).toEqual([
      "burger",
      "history-back",
      "history-forward",
      "basename",
      "provisional",
      "comments",
      "more",
      "tools",
    ]);
    expect(p.topRow).toBe(false);
    expect(p.hideRefPicker).toBe(true);
  });

  it("phone pane 2: back, basename, close only (no toolbar, forward, burger or tools)", () => {
    const p = paneHeaderPlan(true, 2, true);
    expect(p.items).toEqual(["history-back", "basename", "provisional", "close"]);
    for (const gone of ["history-forward", "burger", "tools", "toolbar", "comments", "more"] as const) {
      expect(p.items).not.toContain(gone);
    }
    expect(p.topRow).toBe(false);
  });

  it("diff, story and sentinel views (no pane header) keep the old header row on a phone", () => {
    for (const pane of [1, 2] as const) {
      expect(paneHeaderPlan(true, pane, false)).toEqual({ topRow: true, hideRefPicker: false, items: [] });
    }
  });

  it("desktop is unchanged: top row kept, ref picker kept, toolbar only in pane 1", () => {
    const one = paneHeaderPlan(false, 1, true);
    expect(one.topRow).toBe(true);
    expect(one.hideRefPicker).toBe(false);
    expect(one.items).toEqual(["history-back", "history-forward", "basename", "provisional", "toolbar"]);
    const two = paneHeaderPlan(false, 2, true);
    expect(two.items).toEqual(["history-back", "history-forward", "basename", "provisional"]);
    expect(one.items).not.toContain("burger");
    expect(one.items).not.toContain("tools");
  });
});
