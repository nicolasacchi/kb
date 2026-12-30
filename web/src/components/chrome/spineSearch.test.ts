import { describe, expect, it } from "vitest";
import { spineHasSearch } from "./Header";

describe("spineHasSearch", () => {
  it("omits the Spine launcher where the page has a field of its own", () => {
    expect(spineHasSearch("/search")).toBe(false);
    expect(spineHasSearch("/")).toBe(true);
    expect(spineHasSearch("/", true)).toBe(false);
    expect(spineHasSearch("/memory")).toBe(true);
    expect(spineHasSearch("/a/canon/x.html")).toBe(true);
  });
});
