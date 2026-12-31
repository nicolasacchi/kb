import { describe, expect, it } from "vitest";
import { KEY_STEP_CH, MIN_CH, READING, draggedWidth, otherWidth, shownCh, widthCss, widthForKey } from "./convWidth";

const at = { room: 180, snap: 3, kept: 100 };

describe("the width of the conversation", () => {
  it("full is all the room of any window; a width in characters is capped by the room and not lost", () => {
    expect(widthCss({ ch: 80, full: true })).toBe("100cqi");
    expect(widthCss({ ch: 150, full: false })).toBe("150ch");
    expect(shownCh({ ch: 80, full: true }, 180)).toBe(180);
    expect(shownCh({ ch: 150, full: false }, 120)).toBe(120);
  });

  it("a drag stops softly at the reading width and at the full one, and hard at the least", () => {
    expect(draggedWidth(98, at)).toEqual(READING);
    expect(draggedWidth(103, at)).toEqual(READING);
    expect(draggedWidth(104.26, at)).toEqual({ ch: 104.3, full: false });
    expect(draggedWidth(178, { ...at, kept: 80 })).toEqual({ ch: 80, full: true });
    expect(draggedWidth(12, at)).toEqual({ ch: MIN_CH, full: false });
  });

  it("the keys: a step each way, Home and End, and no step over the reading width", () => {
    const w = (ch: number) => ({ ch, full: false });
    expect(widthForKey("ArrowRight", w(120), 180)).toEqual(w(120 + KEY_STEP_CH));
    expect(widthForKey("ArrowLeft", w(120), 180)).toEqual(w(120 - KEY_STEP_CH));
    expect(widthForKey("ArrowRight", w(98), 180)).toEqual(READING);
    expect(widthForKey("ArrowLeft", w(102), 180)).toEqual(READING);
    expect(widthForKey("ArrowRight", w(178), 180)).toEqual({ ch: 178, full: true });
    // From full, and from a width that has no room here, it starts at what shows.
    expect(widthForKey("ArrowLeft", { ch: 100, full: true }, 180)).toEqual(w(176));
    expect(widthForKey("ArrowLeft", w(300), 180)).toEqual(w(176));
    expect(widthForKey("ArrowLeft", w(61), 180)).toEqual(w(MIN_CH));
    expect(widthForKey("Home", w(120), 180)).toEqual(w(MIN_CH));
    expect(widthForKey("End", w(120), 180)).toEqual({ ch: 120, full: true });
    expect(widthForKey("ArrowUp", w(120), 180)).toBeNull();
  });

  it("the button: full, and back to the chosen width; to the reading width where the chosen one fills the room", () => {
    const w = (ch: number, full = false) => ({ ch, full });
    expect(otherWidth(w(80), 180)).toEqual(w(80, true));
    expect(otherWidth(w(80, true), 180)).toEqual(w(80));
    expect(otherWidth(w(150), 120)).toEqual(READING);
    expect(otherWidth(w(150, true), 120)).toEqual(READING);
    // The arrow keys went up to full step by step: the way back is one that is seen.
    expect(otherWidth(w(178, true), 180)).toEqual(READING);
    // No room for the reading width.
    expect(otherWidth(w(86, true), 90)).toEqual(w(86));
    expect(otherWidth(w(100), 90)).toBeNull();
    expect(otherWidth(w(100, true), 90)).toBeNull();
    expect(otherWidth(READING, 0)).toBeNull();
  });
});
