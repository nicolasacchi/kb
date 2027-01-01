import { describe, expect, it } from "vitest";
import { keepScope } from "../hub/scopeHere";
import { parseHubUrl } from "../hub/termHub";
import {
  activePane,
  besidePane,
  clampShare,
  mountOrder,
  otherPane,
  panesOf,
  replacePane,
  shareForKey,
  shareRange,
  splitUrl,
  swapPanes,
} from "./splitModel";

const here = (...ids: string[]) => (id: string): boolean => ids.includes(id);

describe("the address", () => {
  it("can say another choice for the window than the one it has, also everything", () => {
    keepScope("/terminals", "?project=alpha");
    expect(splitUrl(["a", "b"])).toBe("/terminals/a?project=alpha&beside=b");
    expect(splitUrl(["a", "b"], { project: "beta" })).toBe("/terminals/a?project=beta&beside=b");
    expect(splitUrl(["a"], null)).toBe("/terminals/a");
    keepScope("/terminals", "");
  });

  it("one id is one terminal; two that exist are two, left first", () => {
    expect(panesOf("a", "", here("a", "b"))).toEqual({ ids: ["a"], problem: null });
    expect(panesOf("a", "?beside=b", here("a", "b"))).toEqual({ ids: ["a", "b"], problem: null });
  });

  it("the same id twice is one terminal, and says so", () => {
    expect(panesOf("a", "?beside=a", here("a"))).toEqual({ ids: ["a"], problem: "same" });
  });

  it.each(["?beside=zz", "?beside=", "?beside=../etc", "?beside=UPPER"])("a right side that is no terminal (%s) leaves the left one, and says so", (search) => {
    expect(panesOf("a", search, here("a", "b"))).toEqual({ ids: ["a"], problem: "missing" });
  });

  it("a left side that is gone leaves the right one", () => {
    expect(panesOf("gone", "?beside=b", here("b"))).toEqual({ ids: ["b"], problem: "missing" });
    expect(panesOf(null, "?beside=b", here("b"))).toEqual({ ids: ["b"], problem: "missing" });
  });

  it("no terminal on either side is no page", () => {
    expect(panesOf("a", "?beside=b", here())).toBeNull();
    expect(panesOf("a", "?beside=a", here())).toBeNull();
    expect(panesOf(null, "", here("a"))).toBeNull();
  });

  it("what is written is what is read", () => {
    expect(splitUrl(["a"])).toBe("/terminals/a");
    expect(splitUrl(["a", "b-1"])).toBe("/terminals/a?beside=b-1");
    keepScope("/terminals", "?project=my+app");
    const url = splitUrl(["a", "b-1"]);
    keepScope("/terminals", "");
    // What the window is about goes along, and neither word swallows the other.
    expect(url).toBe("/terminals/a?project=my+app&beside=b-1");
    const [path, search] = url.split("?");
    expect(parseHubUrl(path, search).scope).toEqual({ project: "my app" });
    expect(panesOf("a", search, () => true)).toEqual({ ids: ["a", "b-1"], problem: null });
    expect(panesOf("a", "?beside=b-1", here("a", "b-1"))?.ids).toEqual(["a", "b-1"]);
  });
});

describe("which pane is active", () => {
  it("the left one on a page that just opened", () => {
    expect(activePane(null, ["a", "b"])).toEqual({ id: "a", side: 0 });
  });
  it("the same terminal, wherever it stands now", () => {
    expect(activePane({ id: "b", side: 1 }, ["b", "a"])).toEqual({ id: "b", side: 0 });
    expect(activePane({ id: "a", side: 0 }, ["b", "a"])).toEqual({ id: "a", side: 1 });
  });
  it("a terminal that took the active one's place, on either side", () => {
    expect(activePane({ id: "b", side: 1 }, ["a", "c"])).toEqual({ id: "c", side: 1 });
    expect(activePane({ id: "a", side: 0 }, ["c", "b"])).toEqual({ id: "c", side: 0 });
  });
  it("the one that is left when the active one goes", () => {
    expect(activePane({ id: "b", side: 1 }, ["a"])).toEqual({ id: "a", side: 0 });
  });
});

describe("what a gesture makes of the pair", () => {
  it("opening replaces one pane and leaves the other where it is", () => {
    expect(replacePane(["a", "b"], "b", "c")).toEqual(["a", "c"]);
    expect(replacePane(["a", "b"], "a", "c")).toEqual(["c", "b"]);
    expect(replacePane(["a"], "a", "c")).toEqual(["c"]);
  });
  it("beside: on the right of a terminal alone, else in the place of the one that is not active", () => {
    expect(besidePane(["a"], "a", "c")).toEqual(["a", "c"]);
    expect(besidePane(["a", "b"], "a", "c")).toEqual(["a", "c"]);
    expect(besidePane(["a", "b"], "b", "c")).toEqual(["c", "b"]);
  });
  it("closing leaves the other one", () => {
    expect(otherPane(["a", "b"], "a")).toBe("b");
    expect(otherPane(["a", "b"], "b")).toBe("a");
    expect(otherPane(["a", "b"], "x")).toBeNull();
    expect(otherPane(["a"], "a")).toBeNull();
  });
  it("a swap changes the sides and moves no element; anything else is mounted left to right", () => {
    expect(swapPanes(["a", "b"])).toEqual(["b", "a"]);
    expect(mountOrder(["a", "b"], ["b", "a"])).toEqual(["a", "b"]);
    expect(mountOrder(["a"], ["a", "b"])).toEqual(["a", "b"]);
    expect(mountOrder(["a", "b"], ["b", "c"])).toEqual(["b", "c"]);
  });
});

describe("the divider's numbers", () => {
  it("neither pane gets under its minimum; two minimums that do not fit are two halves", () => {
    expect(shareRange(1000, 300)).toEqual({ min: 30, max: 70 });
    expect(shareRange(500, 300)).toEqual({ min: 50, max: 50 });
    expect(clampShare(10, { min: 30, max: 70 })).toBe(30);
    expect(clampShare(90, { min: 30, max: 70 })).toBe(70);
  });
  it("the arrows step to even stops, so equal halves can be reached from any width", () => {
    const range = { min: 30, max: 70 };
    expect(shareForKey("ArrowRight", 47.3, range)).toBe(48);
    expect(shareForKey("ArrowRight", 48, range)).toBe(50);
    expect(shareForKey("ArrowLeft", 52.9, range)).toBe(52);
    expect(shareForKey("ArrowLeft", 52, range)).toBe(50);
    expect(shareForKey("ArrowLeft", 30, range)).toBe(30);
    expect(shareForKey("Home", 50, range)).toBe(30);
    expect(shareForKey("End", 50, range)).toBe(70);
    expect(shareForKey("Enter", 50, range)).toBeNull();
  });
});
