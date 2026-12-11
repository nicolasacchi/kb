import { describe, expect, it } from "vitest";
import { TAB_WORDS, tabShowsWord, verdictCaption } from "./reviewPhone";

describe("verdictCaption", () => {
  const HINT = "writes are loopback-only";
  it("is the one loopback sentence when the pre-probe refuses or a write was refused", () => {
    expect(verdictCaption(false, false, HINT)).toBe(HINT);
    expect(verdictCaption(true, true, HINT)).toBe(HINT);
    expect(verdictCaption(false, true, HINT)).toBe(HINT);
  });
  it("is null when the write is admitted", () => {
    expect(verdictCaption(true, false, HINT)).toBeNull();
  });
});

describe("phone tab words", () => {
  it("has a short word for every cockpit view", () => {
    expect(Object.keys(TAB_WORDS).sort()).toEqual(["doc", "files", "map", "order", "report", "timeline"]);
    for (const w of Object.values(TAB_WORDS)) expect(w.length).toBeLessThanOrEqual(6);
  });
  it("shows the word only on the active tab", () => {
    expect(tabShowsWord(true)).toBe(true);
    expect(tabShowsWord(false)).toBe(false);
  });
});
