import { describe, expect, it } from "vitest";
import { foldedText } from "./slateFolded";

describe("foldedText()", () => {
  it("names each folded kind with its count", () => {
    expect(
      foldedText({ folded_now: 7, folded_ask: 1, folded_hand: 2, folded_found_idea: 3 }),
    ).toBe("7 older status lines, 2 older hands, 1 older ask, 3 older found posts");
  });

  it("is empty when nothing is folded, and reads an older daemon's board", () => {
    expect(
      foldedText({ folded_now: 0, folded_ask: 0, folded_hand: 0, folded_found_idea: 0 }),
    ).toBe("");
    expect(foldedText({ folded_found_idea: 1 })).toBe("1 older found post");
  });
});
