// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { lastOf, noteLast, noteSeen, noteVisit, resetVisitsForTest, seen, visitedBefore } from "./visits";

afterEach(() => resetVisitsForTest());

describe("the terminal that was open before", () => {
  it("is nobody at first, then the one left last; two go back and forth", () => {
    noteVisit("a");
    expect(visitedBefore("a")).toBeNull();
    noteVisit("b");
    expect(visitedBefore("b")).toBe("a");
    noteVisit("a");
    expect(visitedBefore("a")).toBe("b");
    noteVisit("a");
    expect(visitedBefore("a")).toBe("b");
    noteVisit("c");
    expect(visitedBefore("c")).toBe("a");
  });

  it("on a page that shows none it is the last one that was open", () => {
    noteVisit("a");
    noteVisit("b");
    expect(visitedBefore(null)).toBe("b");
  });

  it("outlives a reload of the tab, and unreadable storage is no visit", () => {
    noteVisit("a");
    noteVisit("b");
    resetVisitsForTest(false);
    expect(visitedBefore("b")).toBe("a");
    window.sessionStorage.setItem("kb.term.visits", "{not json");
    resetVisitsForTest(false);
    expect(visitedBefore("b")).toBeNull();
  });
});

describe("the last terminal of a window's choice", () => {
  beforeEach(() => resetVisitsForTest());

  it("is kept for each choice", () => {
    noteLast("project:kb", "a");
    noteLast("project:shop", "b");
    noteLast("project:kb", "c");
    expect([lastOf("project:kb"), lastOf("project:shop"), lastOf("group:g")]).toEqual(["c", "b", null]);
  });

  it("is this tab's own before the newest of any tab, which stands in for a tab that has none", () => {
    noteLast("project:kb", "a");
    // Another tab.
    window.localStorage.setItem("kb.term.last", JSON.stringify([["project:kb", "z"], ["project:shop", "y"]]));
    expect(lastOf("project:kb")).toBe("a");
    expect(lastOf("project:shop")).toBe("y");
  });

  it("holds twenty choices, and what is broken in the storage is nothing", () => {
    for (let i = 0; i < 25; i++) noteLast(`project:p${i}`, "a");
    expect(lastOf("project:p24")).toBe("a");
    expect(lastOf("project:p4")).toBeNull();
    for (const at of [window.sessionStorage, window.localStorage]) at.setItem("kb.term.last", '{"a":1}');
    expect(lastOf("project:p24")).toBeNull();
  });

  it("a choice was shown in this tab, also after a reload", () => {
    expect(seen("project:kb")).toBe(false);
    noteSeen("project:kb");
    resetVisitsForTest(false);
    expect([seen("project:kb"), seen("project:shop")]).toEqual([true, false]);
  });
});
