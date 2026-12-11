import { describe, expect, it } from "vitest";
import { moreRows } from "./reviewPhone";

describe("moreRows", () => {
  it("lists Work this review, Guided tour, Snapshot, Close, Delete in that order with their existing hooks", () => {
    const rows = moreRows({ state: "open" }, false);
    expect(rows.map((r) => r.key)).toEqual(["work-this", "tour", "snapshot", "toggle-state", "delete"]);
    expect(rows.map((r) => r.hook)).toEqual([
      "data-kbc-review-work-this",
      "data-kbc-review-tour-start",
      "data-kbc-review-snapshot",
      "data-kbc-review-toggle-state",
      "data-kbc-review-delete",
    ]);
  });

  it("marks only Delete as danger", () => {
    const rows = moreRows({ state: "open" }, false);
    expect(rows.filter((r) => r.danger).map((r) => r.key)).toEqual(["delete"]);
  });

  it("disables Work this review once it is the current review, and relabels it", () => {
    const row = moreRows({ state: "open" }, true)[0];
    expect(row.disabled).toBe(true);
    expect(row.label).toBe("Working this review");
    expect(moreRows({ state: "open" }, false)[0].disabled).toBe(false);
  });

  it("offers Reopen on a closed review and disables Snapshot there", () => {
    const rows = moreRows({ state: "closed" }, false);
    expect(rows.find((r) => r.key === "toggle-state")?.label).toBe("Reopen review");
    expect(rows.find((r) => r.key === "snapshot")?.disabled).toBe(true);
    expect(moreRows({ state: "open" }, false).find((r) => r.key === "toggle-state")?.label).toBe("Close review");
  });

  it("disables a row while its mutation is pending", () => {
    const rows = moreRows({ state: "open" }, false, { snapshot: true, patch: true, del: true });
    expect(rows.find((r) => r.key === "snapshot")?.disabled).toBe(true);
    expect(rows.find((r) => r.key === "toggle-state")?.disabled).toBe(true);
    expect(rows.find((r) => r.key === "delete")?.disabled).toBe(true);
    expect(rows.find((r) => r.key === "snapshot")?.label).toBe("Capturing…");
  });
});
