import { describe, expect, it } from "vitest";
import {
  nearestScrollDelta,
  opensHere,
  railMarkName,
  rovingIndex,
  rovingStop,
  runSummary,
  scrollEdges,
} from "./railModel";

describe("runSummary", () => {
  it("lists only the states that have terminals, in attention order", () => {
    expect(runSummary(["idle", "working", "idle", "needs", "working"])).toBe("1 needs you · 2 working · 2 idle");
    expect(runSummary(["ended", "starting", "stalled"])).toBe("1 stalled · 1 starting · 1 ended");
  });

  it("is empty for no terminals", () => {
    expect(runSummary([])).toBe("");
  });
});

describe("railMarkName", () => {
  const base = { title: "Fix login", run: "working" as const, project: "kb", asks: false, finished: false };

  it("reads title, run word and project", () => {
    expect(railMarkName(base)).toBe("Fix login, working, kb");
    expect(railMarkName({ ...base, run: "needs" })).toBe("Fix login, needs you, kb");
  });

  it("adds the attention marks in words", () => {
    expect(railMarkName({ ...base, asks: true })).toBe("Fix login, working, kb, asks for you");
    expect(railMarkName({ ...base, run: "idle", finished: true })).toBe("Fix login, idle, kb, finished");
    expect(railMarkName({ ...base, asks: true, finished: true })).toBe("Fix login, working, kb, asks for you, finished");
  });
});

describe("rovingIndex", () => {
  it("steps by one and stops at the ends", () => {
    expect(rovingIndex("ArrowDown", 0, 3)).toBe(1);
    expect(rovingIndex("ArrowUp", 2, 3)).toBe(1);
    expect(rovingIndex("ArrowDown", 2, 3)).toBeNull();
    expect(rovingIndex("ArrowUp", 0, 3)).toBeNull();
  });

  it("Home and End jump to the ends, and are nothing when already there", () => {
    expect(rovingIndex("Home", 2, 3)).toBe(0);
    expect(rovingIndex("End", 0, 3)).toBe(2);
    expect(rovingIndex("Home", 0, 3)).toBeNull();
    expect(rovingIndex("End", 2, 3)).toBeNull();
  });

  it("ignores other keys and an item that is not in the list", () => {
    expect(rovingIndex("Enter", 1, 3)).toBeNull();
    expect(rovingIndex("ArrowRight", 1, 3)).toBeNull();
    expect(rovingIndex("ArrowDown", -1, 3)).toBeNull();
    expect(rovingIndex("ArrowDown", 0, 0)).toBeNull();
  });
});

describe("rovingStop", () => {
  const ids = ["a", "b", "c"];

  it("prefers the focused item, then the open terminal, then the first", () => {
    expect(rovingStop(ids, "c", "b")).toBe("c");
    expect(rovingStop(ids, null, "b")).toBe("b");
    expect(rovingStop(ids, null, null)).toBe("a");
  });

  it("skips ids that are no longer listed", () => {
    expect(rovingStop(ids, "gone", "b")).toBe("b");
    expect(rovingStop(ids, "gone", "also-gone")).toBe("a");
    expect(rovingStop([], "a", "a")).toBeNull();
  });
});

describe("scrollEdges", () => {
  it("reports an edge only when there is content beyond it", () => {
    expect(scrollEdges(0, 200, 200)).toEqual({ top: false, bottom: false });
    expect(scrollEdges(0, 200, 500)).toEqual({ top: false, bottom: true });
    expect(scrollEdges(120, 200, 500)).toEqual({ top: true, bottom: true });
    expect(scrollEdges(300, 200, 500)).toEqual({ top: true, bottom: false });
  });

  it("ignores a sub-pixel remainder at either end", () => {
    expect(scrollEdges(0.6, 200, 500)).toEqual({ top: false, bottom: true });
    expect(scrollEdges(299.5, 200, 500)).toEqual({ top: true, bottom: false });
  });
});

describe("nearestScrollDelta", () => {
  it("is 0 for an item already inside the margins", () => {
    expect(nearestScrollDelta(100, 300, 130, 162, 24)).toBe(0);
    expect(nearestScrollDelta(100, 300, 124, 276, 24)).toBe(0);
  });

  it("moves up just enough for an item above, down just enough for one below", () => {
    expect(nearestScrollDelta(100, 300, 60, 92, 24)).toBe(-64);
    expect(nearestScrollDelta(100, 300, 110, 142, 24)).toBe(-14);
    expect(nearestScrollDelta(100, 300, 400, 432, 24)).toBe(156);
    expect(nearestScrollDelta(100, 300, 260, 292, 24)).toBe(16);
  });
});

describe("opensHere", () => {
  const plain = { button: 0, metaKey: false, ctrlKey: false, shiftKey: false };

  it("is true only for an unmodified primary press", () => {
    expect(opensHere(plain)).toBe(true);
    expect(opensHere({ ...plain, button: 1 })).toBe(false);
    expect(opensHere({ ...plain, button: 2 })).toBe(false);
    expect(opensHere({ ...plain, ctrlKey: true })).toBe(false);
    expect(opensHere({ ...plain, metaKey: true })).toBe(false);
    expect(opensHere({ ...plain, shiftKey: true })).toBe(false);
  });
});
