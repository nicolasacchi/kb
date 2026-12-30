import { describe, expect, it } from "vitest";
import { firstToOffer, outsideMark, saveInGroups, saveInText } from "./saveIn";

const seen = (kb: string, over = {}) => ({ kb, readers: false, guests: false, public_repo: false, ...over });
const at = {
  label: "garden",
  corpora: ["plans", "research"],
  outside: [seen("plans", { public_repo: true }), seen("recipes", { readers: true, guests: true })],
};

describe("save in", () => {
  it("puts the corpora of the project first, in the project's order, and loses none", () => {
    const rows = ["atlas", "research", "plans"].map((name) => ({ name }));
    const { mine, others } = saveInGroups(rows, ["plans", "gone", "research"]);
    expect(mine.map((k) => k.name)).toEqual(["plans", "research"]);
    expect(others.map((k) => k.name)).toEqual(["atlas"]);
  });
  it("starts on none that somebody outside can see", () => {
    expect(firstToOffer(at)).toBe("research");
    expect(firstToOffer({ ...at, corpora: ["plans"] })).toBeNull();
    expect(firstToOffer({ ...at, corpora: [] })).toBeNull();
  });
  it("says what is known of the chosen one, and never that one is private", () => {
    expect(saveInText("plans", at)).toBe("Belongs to garden. It is in a public repository.");
    expect(saveInText("research", at)).toBe("Belongs to garden.");
    expect(saveInText("recipes", at)).toBe("Reader links can show it to others. Guest keys can show it to outside agents.");
    expect(saveInText("atlas", at)).toBe("");
    expect(["plans", "recipes", "atlas"].map((k) => outsideMark(k, at))).toEqual([" (public)", " (open outside)", ""]);
  });
});
