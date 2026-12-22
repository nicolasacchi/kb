// TERMUI — placePeek: the card sits beside its trigger and never leaves the viewport.
import { describe, expect, it } from "vitest";
import { placePeek } from "./peekPlace";

const VIEW = { width: 1200, height: 800 };
const CARD = { width: 416, height: 300 };
const at = (left: number, top: number, w = 200, h = 40) => ({ left, top, right: left + w, bottom: top + h });

describe("placePeek", () => {
  it("right: 8 px past the trigger's right edge, top aligned to it", () => {
    expect(placePeek(at(0, 100), "right", CARD, VIEW)).toEqual({ left: 208, top: 100 });
  });

  it("right flips to the left when the card would overflow the viewport", () => {
    // The trigger hugs the right edge (a right rail): 1000 + 8 + 416 > 1200.
    expect(placePeek(at(1000, 100, 192), "right", CARD, VIEW)).toEqual({ left: 1000 - 8 - 416, top: 100 });
  });

  it("left: 8 px before the trigger's left edge; flips right when there is no room", () => {
    expect(placePeek(at(900, 100), "left", CARD, VIEW)).toEqual({ left: 900 - 8 - 416, top: 100 });
    expect(placePeek(at(100, 100), "left", CARD, VIEW)).toEqual({ left: 308, top: 100 });
  });

  it("when neither side fits, the asked side is kept and clamped into the viewport", () => {
    const narrow = { width: 500, height: 800 };
    expect(placePeek(at(150, 100), "right", CARD, narrow)).toEqual({ left: 500 - 8 - 416, top: 100 });
    expect(placePeek(at(150, 100), "left", CARD, narrow)).toEqual({ left: 8, top: 100 });
  });

  it("clamps the top so the whole card stays visible", () => {
    expect(placePeek(at(0, 700), "right", CARD, VIEW).top).toBe(800 - 8 - 300);
    expect(placePeek(at(0, -50), "right", CARD, VIEW).top).toBe(8);
    // Taller than the viewport: the top edge wins.
    expect(placePeek(at(0, 300), "right", { width: 416, height: 900 }, VIEW).top).toBe(8);
  });

  it("below: under the trigger, left aligned; above when there is no room under", () => {
    expect(placePeek(at(300, 100), "below", CARD, VIEW)).toEqual({ left: 300, top: 148 });
    expect(placePeek(at(300, 600), "below", CARD, VIEW)).toEqual({ left: 300, top: 600 - 8 - 300 });
    // A wide trigger near the right edge: the card is pulled back inside.
    expect(placePeek(at(1000, 100), "below", CARD, VIEW).left).toBe(1200 - 8 - 416);
  });

  it("an unmeasured card (0 x 0) is anchored like a measured one", () => {
    expect(placePeek(at(0, 100), "right", { width: 0, height: 0 }, VIEW)).toEqual({ left: 208, top: 100 });
  });
});
