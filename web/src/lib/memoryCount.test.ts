import { describe, expect, it } from "vitest";
import { isCapped, memoryBasisText, memoryCountText, RECALL_CAP, type MemoryCount } from "./memoryCount";

const base: MemoryCount = { shown: 3, total: null, query: "", fromSession: false };

describe("memoryCountText", () => {
  it("counts plainly when every row is here", () => {
    expect(memoryCountText({ ...base, total: 3 })).toBe("3 memories");
    expect(memoryCountText({ ...base, shown: 1, total: 1 })).toBe("1 memory");
    expect(memoryCountText({ ...base, shown: 1209, total: 1209 })).toBe("1,209 memories");
  });

  it("names the total while more rows can be loaded", () => {
    expect(memoryCountText({ ...base, shown: 50, total: 1034 })).toBe("50 of 1,034 memories");
    expect(memoryCountText({ ...base, shown: 1000, total: 1034 })).toBe("1,000 of 1,034 memories");
  });

  it("a filter says how many match, and that a full answer holds only the best", () => {
    expect(memoryCountText({ ...base, query: "tabs" })).toBe("3 match \u201ctabs\u201d");
    expect(memoryCountText({ ...base, shown: 1, query: "tabs" })).toBe("1 matches \u201ctabs\u201d");
    expect(memoryCountText({ ...base, shown: RECALL_CAP, query: "tabs" })).toBe(
      "the 50 best matches for \u201ctabs\u201d",
    );
  });

  it("a session's list is complete however long it is", () => {
    const session = { ...base, shown: 80, query: "tabs", fromSession: true };
    expect(isCapped(session)).toBe(false);
    expect(memoryCountText(session)).toBe("80 memories from this session");
  });
});

describe("memoryBasisText", () => {
  it("says whether a number is of the loaded rows or of the whole list", () => {
    expect(memoryBasisText({ ...base, shown: 100, total: 1034 })).toBe(
      "From the 100 memories loaded so far, of 1,034.",
    );
    expect(memoryBasisText({ ...base, total: 3 })).toBe("From all 3 memories in this list.");
    expect(memoryBasisText({ ...base, shown: 1, total: 1 })).toBe("From the one memory in this list.");
    expect(memoryBasisText({ ...base, shown: RECALL_CAP, query: "tabs" })).toBe("From the 50 best matches.");
  });
});
