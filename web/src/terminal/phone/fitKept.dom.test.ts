// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { FIT_KEPT_KEY, FIT_KEPT_MAX, __resetFitKept, dropFit, keepFit, keptFit } from "./fitKept";

const clear = (): void => {
  window.localStorage.clear();
  __resetFitKept();
};
beforeEach(clear);
afterEach(clear);

describe("the terminals a phone keeps fitted", () => {
  it("are remembered across a load of the page, each by itself, until the grid is released", () => {
    keepFit("a", 700);
    keepFit("b", 640);
    __resetFitKept();
    expect([keptFit("a"), keptFit("b"), keptFit("c")]).toEqual([700, 640, null]);
    dropFit("a");
    __resetFitKept();
    expect([keptFit("a"), keptFit("b")]).toEqual([null, 640]);
  });

  it("are bounded: the one fitted longest ago is forgotten first", () => {
    for (let i = 0; i < FIT_KEPT_MAX; i += 1) keepFit(`t${i}`, 700);
    keepFit("t0", 500);
    keepFit("new", 700);
    expect([keptFit("t0"), keptFit("t1"), keptFit("new")]).toEqual([500, null, 700]);
  });

  it("a stored value that is not ours is nothing", () => {
    for (const raw of ["{", '{"a":1}', '[["a"],["b","x"],["c",-1],3]']) {
      window.localStorage.setItem(FIT_KEPT_KEY, raw);
      __resetFitKept();
      expect([keptFit("a"), keptFit("b"), keptFit("c")]).toEqual([null, null, null]);
    }
  });
});
