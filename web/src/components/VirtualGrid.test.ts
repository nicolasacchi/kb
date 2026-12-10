import { describe, expect, it } from "vitest";
import { DESKTOP_ROW_STRIDE, GRID_ROW_GAP, PHONE_CARD_H, PHONE_ROW_STRIDE } from "./VirtualGrid";
import { PHONE_LIST_ROW_ESTIMATE } from "./VirtualList";

// PHUI2 LIB: the phone card height and the virtualizer stride are ONE coupled pair, like the desktop 196 + 14.
describe("grid and list strides", () => {
  it("the phone stride is the phone card height plus the row gap", () => {
    expect(PHONE_ROW_STRIDE).toBe(PHONE_CARD_H + GRID_ROW_GAP);
  });

  it("the phone card is compact and the desktop stride is untouched (196 + 14)", () => {
    expect(PHONE_CARD_H).toBe(132);
    expect(PHONE_CARD_H).toBeLessThan(196);
    expect(DESKTOP_ROW_STRIDE).toBe(210);
  });

  it("the phone Index row estimate matches the painted two-line row, not the desktop 32 px stride", () => {
    expect(PHONE_LIST_ROW_ESTIMATE).toBeGreaterThan(32);
    expect(PHONE_LIST_ROW_ESTIMATE).toBe(61);
  });
});
