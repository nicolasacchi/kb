import { describe, expect, it } from "vitest";
import { browserId } from "./browserId";
import { ELSEWHERE_OWNER, chipText, ownerClass, ownerLabel, trustedOwner, webOwns } from "./gridOwner";

describe("grid owner words", () => {
  it("classifies every owner class", () => {
    expect(ownerClass(null)).toBe("free");
    expect(ownerClass(undefined)).toBe("free");
    expect(ownerClass("")).toBe("free");
    expect(ownerClass("kb-term")).toBe("web");
    expect(ownerClass("local:4242")).toBe("local");
    expect(ownerClass("desk-1")).toBe("other");
    // The prefix must be followed by the colon: this is not a local attach.
    expect(ownerClass("localhost")).toBe("other");
  });

  it("chip text for every owner class, never 'this window'", () => {
    const g = { cols: 201, rows: 48 };
    expect(chipText(g, "kb-term")).toBe("201x48 · web");
    expect(chipText(g, "local:9")).toBe("201x48 · local attach");
    expect(chipText(g, null)).toBe("201x48 · free");
    expect(chipText(g, "desk-1")).toBe("201x48 · desk-1");
    expect(chipText(g, undefined)).toBe("201x48");
    for (const o of ["kb-term", "local:9", null, "desk-1"]) expect(ownerLabel(o)).not.toMatch(/window/i);
  });
});

describe("trustedOwner (FUTERMPOLISH W1)", () => {
  const grid = { cols: 120, rows: 40 };
  it("no row: unknown", () => {
    expect(trustedOwner(undefined, grid)).toBeUndefined();
  });
  it("a row of the live size vouches for its owner, free included", () => {
    expect(trustedOwner({ cols: 120, rows: 40, grid_owner: "local:7" }, grid)).toBe("local:7");
    expect(trustedOwner({ cols: 120, rows: 40, grid_owner: null }, grid)).toBeNull();
  });
  it("a row of another size is a stale snapshot: unknown, never free", () => {
    expect(trustedOwner({ cols: 201, rows: 48, grid_owner: null }, grid)).toBeUndefined();
    expect(trustedOwner({ cols: 120, rows: 41, grid_owner: "kb-term" }, grid)).toBeUndefined();
  });
  it("a stale row names no owner, so it is unknown even with the live size carried onto it", () => {
    expect(trustedOwner({ cols: 120, rows: 40, grid_owner: null, stale: true }, grid)).toBeUndefined();
    expect(trustedOwner({ cols: 120, rows: 40, grid_owner: null, stale: true }, null)).toBeUndefined();
    expect(trustedOwner({ cols: 120, rows: 40, grid_owner: null, stale: false }, grid)).toBeNull();
  });
  it("before the first profile there is no live grid to contradict the row", () => {
    expect(trustedOwner({ cols: 201, rows: 48, grid_owner: "kb-term" }, null)).toBe("kb-term");
  });

  it.each([
    ["this browser", { id: browserId(), here: true }, "kb-term"],
    ["another one that is there", { id: "phone000phone000", here: true }, ELSEWHERE_OWNER],
    ["another one that is gone", { id: "phone000phone000", here: false }, "kb-term"],
    ["one nobody named", undefined, "kb-term"],
  ])("a size the web owns, chosen by %s", (_who, grid_browser, want) => {
    const row = { cols: 120, rows: 40, grid_owner: "kb-term", grid_browser };
    expect(trustedOwner(row, grid)).toBe(want);
    expect(webOwns(want)).toBe(true);
    // A local attach that took it since is the owner, whatever browser had it before.
    expect(trustedOwner({ ...row, grid_owner: "local:7" }, grid)).toBe("local:7");
  });

  it("elsewhere is a word of its own, and never a free size", () => {
    expect(ownerClass(ELSEWHERE_OWNER)).toBe("elsewhere");
    expect(chipText(grid, ELSEWHERE_OWNER)).toBe("120x40 · another browser");
    for (const o of [null, undefined, "local:7", "desk-1"]) expect(webOwns(o)).toBe(false);
  });
});
