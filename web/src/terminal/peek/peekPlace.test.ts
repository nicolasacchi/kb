// TERMUI — placePeek: the card sits beside its trigger, stays in the viewport and never covers the trigger.
import { describe, expect, it } from "vitest";
import type { PeekRect, PeekSide } from "./peekControl";
import { PEEK_EDGE, PEEK_GAP, placePeek, type PeekBox } from "./peekPlace";

const VIEW = { width: 1200, height: 800 };
const CARD = { width: 416, height: 300 };
const at = (left: number, top: number, w = 200, h = 40): PeekRect => ({ left, top, right: left + w, bottom: top + h });

/** The box the card really takes: what it wants, cut to the placement's caps. */
function drawn(rect: PeekRect, side: PeekSide, card: PeekBox, view: PeekBox): PeekRect {
  const p = placePeek(rect, side, card, view);
  return {
    left: p.left,
    top: p.top,
    right: p.left + Math.min(card.width, p.maxWidth),
    bottom: p.top + Math.min(card.height, p.maxHeight),
  };
}

describe("placePeek", () => {
  it("right: 8 px past the trigger's right edge, top aligned to it", () => {
    expect(placePeek(at(0, 100), "right", CARD, VIEW)).toMatchObject({ left: 208, top: 100 });
  });

  it("right flips to the left when the card would overflow the viewport", () => {
    // The trigger hugs the right edge (a right rail): 1000 + 8 + 416 > 1200.
    expect(placePeek(at(1000, 100, 192), "right", CARD, VIEW)).toMatchObject({ left: 1000 - 8 - 416, top: 100 });
  });

  it("left: 8 px before the trigger's left edge; flips right when there is no room", () => {
    expect(placePeek(at(900, 100), "left", CARD, VIEW)).toMatchObject({ left: 900 - 8 - 416, top: 100 });
    expect(placePeek(at(100, 100), "left", CARD, VIEW)).toMatchObject({ left: 308, top: 100 });
  });

  it("a card that fits is not capped below its size", () => {
    const p = placePeek(at(0, 100), "right", CARD, VIEW);
    expect(p.maxWidth).toBeGreaterThanOrEqual(CARD.width);
    expect(p.maxHeight).toBeGreaterThanOrEqual(CARD.height);
  });

  it("when neither side fits, the roomier side is taken and the card is capped to its room", () => {
    // 120 px to the left of the trigger, 284 px to its right: both less than the card.
    const view = { width: 700, height: 800 };
    for (const side of ["right", "left"] as const) {
      expect(placePeek(at(136, 100, 264), side, CARD, view)).toMatchObject({ left: 408, maxWidth: 284 });
    }
    // Roomier on the left: the capped card ends 8 px before the trigger.
    expect(placePeek(at(300, 100, 264), "right", CARD, view)).toMatchObject({ left: 8, maxWidth: 284 });
    // A tie goes to the asked side.
    const tie = { width: 500, height: 800 };
    expect(placePeek(at(150, 100), "right", CARD, tie)).toMatchObject({ left: 358, maxWidth: 134 });
    expect(placePeek(at(150, 100), "left", CARD, tie)).toMatchObject({ left: 8, maxWidth: 134 });
  });

  it("clamps the top so the whole card stays visible", () => {
    expect(placePeek(at(0, 700), "right", CARD, VIEW).top).toBe(800 - 8 - 300);
    expect(placePeek(at(0, -50), "right", CARD, VIEW).top).toBe(8);
    // Taller than the viewport: the top edge wins and the card is capped to the viewport.
    expect(placePeek(at(0, 300), "right", { width: 416, height: 900 }, VIEW)).toMatchObject({ top: 8, maxHeight: 784 });
  });

  it("below: under the trigger, left aligned; above when there is no room under", () => {
    expect(placePeek(at(300, 100), "below", CARD, VIEW)).toMatchObject({ left: 300, top: 148 });
    expect(placePeek(at(300, 600), "below", CARD, VIEW)).toMatchObject({ left: 300, top: 600 - 8 - 300 });
    // A wide trigger near the right edge: the card is pulled back inside.
    expect(placePeek(at(1000, 100), "below", CARD, VIEW).left).toBe(1200 - 8 - 416);
  });

  it("below, 1366x768, a 393 px card on a row in the middle: above the row, capped, not over it", () => {
    // Measured: row y 367..452. Under it 300 px, over it 351 px; the card wants 393.
    const row = { left: 33, right: 1333, top: 367, bottom: 452 };
    const p = placePeek(row, "below", { width: 416, height: 393 }, { width: 1366, height: 768 });
    expect(p).toMatchObject({ top: 8, maxHeight: 351 });
    expect(p.top + p.maxHeight).toBe(row.top - PEEK_GAP);
  });

  it("below, 1440x500, a 393 px card: the roomier side, capped, not over the row", () => {
    const view = { width: 1440, height: 500 };
    const card = { width: 416, height: 393 };
    // More room over the row (265 px against 118 px).
    const low = { left: 33, right: 1407, top: 281, bottom: 366 };
    expect(placePeek(low, "below", card, view)).toMatchObject({ top: 8, maxHeight: 265 });
    // More room under it (263 px against 120 px).
    const high = { left: 33, right: 1407, top: 136, bottom: 221 };
    expect(placePeek(high, "below", card, view)).toMatchObject({ top: 229, maxHeight: 263 });
  });

  it("an unmeasured card (0 x 0) is anchored like a measured one", () => {
    expect(placePeek(at(0, 100), "right", { width: 0, height: 0 }, VIEW)).toMatchObject({ left: 208, top: 100 });
  });

  it("property: whenever the viewport leaves room beside the trigger, the card is inside it and off the trigger", () => {
    // A small deterministic generator: the failing case is reproducible from the loop index.
    let seed = 20261222;
    const rnd = (max: number): number => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return (seed / 2147483648) * max;
    };
    for (let i = 0; i < 4000; i += 1) {
      const view = { width: 320 + Math.floor(rnd(1700)), height: 240 + Math.floor(rnd(1000)) };
      // Fractional boxes, as getBoundingClientRect reports them; partly off-screen ones too.
      const left = rnd(view.width) - 40;
      const top = rnd(view.height) - 40;
      const rect: PeekRect = { left, top, right: left + 1 + rnd(view.width), bottom: top + 1 + rnd(400) };
      const card = { width: Math.floor(rnd(500)), height: Math.floor(rnd(900)) };
      const side = (["right", "left", "below"] as const)[i % 3] ?? "right";
      const box = drawn(rect, side, card, view);
      const where = `#${i} ${side} ${JSON.stringify({ rect, card, view, box })}`;

      const vertical = side === "below";
      const roomBefore = (vertical ? rect.top : rect.left) - PEEK_GAP - PEEK_EDGE;
      const roomAfter = (vertical ? view.height - rect.bottom : view.width - rect.right) - PEEK_GAP - PEEK_EDGE;
      if (roomBefore < 1 && roomAfter < 1) continue;

      const clear = vertical
        ? box.bottom <= rect.top - PEEK_GAP || box.top >= rect.bottom + PEEK_GAP
        : box.right <= rect.left - PEEK_GAP || box.left >= rect.right + PEEK_GAP;
      expect(clear, `covers the trigger: ${where}`).toBe(true);
      expect(box.left >= PEEK_EDGE && box.top >= PEEK_EDGE, `starts outside: ${where}`).toBe(true);
      expect(
        box.right <= view.width - PEEK_EDGE && box.bottom <= view.height - PEEK_EDGE,
        `ends outside: ${where}`,
      ).toBe(true);
    }
  });

  it("a trigger that spans the whole axis cannot be avoided: the card is kept inside the viewport", () => {
    const full = { left: 0, right: 1200, top: 0, bottom: 800 };
    for (const side of ["right", "left", "below"] as const) {
      const box = drawn(full, side, CARD, VIEW);
      expect(box.left).toBeGreaterThanOrEqual(PEEK_EDGE);
      expect(box.top).toBeGreaterThanOrEqual(PEEK_EDGE);
      expect(box.right).toBeLessThanOrEqual(VIEW.width - PEEK_EDGE);
      expect(box.bottom).toBeLessThanOrEqual(VIEW.height - PEEK_EDGE);
    }
  });
});
