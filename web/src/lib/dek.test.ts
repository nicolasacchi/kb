import { describe, expect, it } from "vitest";
import { dekOf } from "./dek";

describe("dekOf", () => {
  it("drops the title the summary opens with, and what glued it on", () => {
    expect(dekOf("Harvest plan", "Harvest plan: pears first")).toBe("pears first");
    expect(dekOf("Harvest plan", "harvest plan Pears first")).toBe("Pears first");
  });

  it("keeps a word that only starts like the title", () => {
    expect(dekOf("Plan", "Planning the year")).toBe("Planning the year");
  });

  it("says nothing when the summary is the title", () => {
    expect(dekOf("Harvest plan", "Harvest plan.")).toBeNull();
    expect(dekOf("Harvest plan", "")).toBeNull();
    expect(dekOf(undefined, undefined)).toBeNull();
  });

  it("takes the Markdown stars off", () => {
    expect(dekOf("A", "It is **not** done, 2 ** 3")).toBe("It is not done, 2 ** 3");
  });
});
