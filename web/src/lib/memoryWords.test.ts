import { describe, expect, it } from "vitest";
import type { RecallHit } from "../api/client";
import { ageText, givenText, linkedText, lostText, reachText } from "./memoryWords";

const linked = (linked_kbs: string[], global = false) => ({ linked_kbs, global }) as unknown as RecallHit;

describe("the words of a memory", () => {
  it("say who gets it, and who would lose it", () => {
    expect(reachText({ every_project: true, projects: [] })).toBe("for every project");
    expect(reachText({ every_project: false, projects: ["alpha", "beta"] })).toBe("for alpha, beta");
    expect(reachText({ every_project: false, projects: [] })).toBe("for no project");
    expect(lostText(undefined)).toBe("Every project that gets it now still gets it.");
    expect(lostText({ every_project: true, projects: [] })).toBe("Other projects will no longer get it.");
    expect(lostText({ every_project: false, projects: ["alpha"] })).toBe("No longer given to: alpha.");
  });

  it("say how old it is and how often agents got it", () => {
    expect([undefined, 0.4, 1.9, 3.2, 59, 61, 729, 800].map(ageText)).toEqual([
      "",
      "today",
      "yesterday",
      "3 days ago",
      "59 days ago",
      "2 months ago",
      "24 months ago",
      "2 years ago",
    ]);
    expect([0, 1, 18].map(givenText)).toEqual(["not given yet", "given to agents once", "given to agents 18 times"]);
  });

  it("name the other projects only", () => {
    expect(linkedText(linked(["memory-alpha", "beta", "alpha"]), "alpha")).toBe("also in beta");
    expect(linkedText(linked(["beta", "alpha"]), null)).toBe("for alpha, beta");
    expect(linkedText(linked(["alpha"]), "alpha")).toBe("");
    expect(linkedText(linked(["alpha"], true), "beta")).toBe("");
  });
});
