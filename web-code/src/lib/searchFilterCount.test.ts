import { describe, expect, it } from "vitest";
import { searchFilterCount } from "./searchFilterCount";

describe("searchFilterCount", () => {
  it("is zero for a bare query and an empty box", () => {
    expect(searchFilterCount("")).toBe(0);
    expect(searchFilterCount("order")).toBe(0);
  });
  it("counts each narrowing clause once", () => {
    expect(searchFilterCount("order lang:ruby")).toBe(1);
    expect(searchFilterCount("order lang:ruby path:app")).toBe(2);
    expect(searchFilterCount("order -lang:ruby")).toBe(1);
    expect(searchFilterCount("order ext:rb")).toBe(1);
  });
  it("counts the facets switch and a sort, which are clauses in the box", () => {
    expect(searchFilterCount("order facets:1")).toBe(1);
    expect(searchFilterCount("order sort:path")).toBe(1);
  });
  it("never counts group: or explain:, and never a quoted look-alike", () => {
    expect(searchFilterCount("order group:file")).toBe(0);
    expect(searchFilterCount("order explain:1")).toBe(0);
    expect(searchFilterCount('find "lang:ruby" in docs')).toBe(0);
  });
});
