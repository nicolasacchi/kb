import { describe, expect, it } from "vitest";
import { isCapped, memoryCountText, RECALL_CAP } from "./memoryCount";

const base = { shown: 3, total: null, query: "", fromSession: false };

describe("memoryCountText", () => {
  it("counts plainly while the page is not full", () => {
    expect(memoryCountText({ ...base, total: 1034 })).toBe("3 memories");
    expect(memoryCountText({ ...base, shown: 1 })).toBe("1 memory");
  });

  it("a full page names the total, and never passes for all of them without one", () => {
    expect(memoryCountText({ ...base, shown: RECALL_CAP, total: 1034 })).toBe("50 of 1,034 memories");
    expect(memoryCountText({ ...base, shown: RECALL_CAP })).toBe("the first 50 memories");
  });

  it("a corpus of exactly one full page is not '50 of 50'", () => {
    expect(memoryCountText({ ...base, shown: RECALL_CAP, total: RECALL_CAP })).toBe("the first 50 memories");
  });

  it("a filter says what it matched, and that a full page holds only the best", () => {
    expect(memoryCountText({ ...base, query: "tabs" })).toBe("3 memories for \u201ctabs\u201d");
    expect(memoryCountText({ ...base, shown: RECALL_CAP, query: "tabs", total: 1034 })).toBe(
      "the 50 best matches for \u201ctabs\u201d",
    );
  });

  it("a session's list is complete however long it is", () => {
    expect(isCapped(80, true)).toBe(false);
    expect(memoryCountText({ ...base, shown: 80, fromSession: true })).toBe("80 memories from this session");
  });
});
