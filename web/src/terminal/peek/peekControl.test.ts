// TERMUI — peekControl: the timing rules of the peek card, on fake timers.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetPeekControl,
  cancelPeek,
  dismissPeek,
  hidePeek,
  movePeek,
  peekMoved,
  peekTarget,
  requestPeek,
  type PeekRect,
} from "./peekControl";

const rect = (top: number): PeekRect => ({ top, left: 0, right: 200, bottom: top + 40 });
const shown = (): string | null => peekTarget()?.termId ?? null;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(1_000_000);
  __resetPeekControl();
});
afterEach(() => {
  __resetPeekControl();
  vi.useRealTimers();
});

describe("peekControl", () => {
  it("shows only after a 300 ms dwell, with the anchor and side it was asked with", () => {
    requestPeek("a", rect(10), "left");
    vi.advanceTimersByTime(299);
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(1);
    expect(peekTarget()).toEqual({ termId: "a", rect: rect(10), side: "left" });
  });

  it("the side defaults to right", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    expect(peekTarget()?.side).toBe("right");
  });

  it("leaving before the dwell ends shows nothing", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(200);
    cancelPeek("a");
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
  });

  it("hides 120 ms after the trigger is left, not before", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(119);
    expect(shown()).toBe("a");
    vi.advanceTimersByTime(1);
    expect(peekTarget()).toBeNull();
  });

  it("coming back to the same trigger within the hide delay keeps the very same card", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    const before = peekTarget();
    cancelPeek("a");
    vi.advanceTimersByTime(100);
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBe(before);
  });

  it("while a card shows, the next trigger replaces it at once and there is still one target", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(50);
    requestPeek("b", rect(60));
    expect(peekTarget()).toEqual({ termId: "b", rect: rect(60), side: "right" });
    // The hide that leaving `a` started must not take `b` down.
    vi.advanceTimersByTime(1000);
    expect(shown()).toBe("b");
  });

  it("a late leave from the old trigger does not hide the new card", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    requestPeek("b", rect(60));
    cancelPeek("a");
    vi.advanceTimersByTime(1000);
    expect(shown()).toBe("b");
  });

  it("a card hidden less than 250 ms ago makes the next one instant; later it dwells again", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(120);
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(249);
    requestPeek("b", rect(60));
    expect(shown()).toBe("b");

    cancelPeek("b");
    vi.advanceTimersByTime(120 + 250);
    requestPeek("c", rect(110));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("c");
  });

  it("a new request during the dwell replaces the pending one and restarts the wait", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(200);
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(299);
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(1);
    expect(shown()).toBe("b");
  });

  it("pointer and focus on one trigger share one dwell", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(200);
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(100);
    expect(shown()).toBe("a");
  });

  it("cancel without an id cancels whatever is pending or showing", () => {
    requestPeek("a", rect(10));
    cancelPeek();
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek();
    vi.advanceTimersByTime(120);
    expect(peekTarget()).toBeNull();
  });

  it("a dismissed card hides at once and stays away until its trigger is left", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    dismissPeek();
    expect(peekTarget()).toBeNull();
    // Still on the trigger: neither a repeat request nor a long wait brings it back.
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
    // Leaving re-arms it, and a dismissal is never "warm": the full dwell applies.
    cancelPeek("a");
    requestPeek("a", rect(10));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("a");
  });

  it("hidePeek hides at once, suppresses nothing, and the next card waits out its dwell again", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    hidePeek();
    expect(peekTarget()).toBeNull();
    // Not warm: another trigger (the row now under the pointer) does not flash up at once.
    requestPeek("b", rect(60));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("b");
    // Not suppressed: the same trigger can ask again without being left first.
    hidePeek();
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("b");
  });

  it("hidePeek drops a leave's pending hide and a request still dwelling", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    hidePeek();
    expect(peekTarget()).toBeNull();
    // The hide a leave started must not make the next request "warm" later on.
    vi.advanceTimersByTime(120);
    requestPeek("b", rect(60));
    expect(peekTarget()).toBeNull();
    hidePeek();
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
  });

  it("peekMoved: more than a pixel on any edge of the showing card's anchor box; never without a card", () => {
    expect(peekMoved(rect(500))).toBe(false);
    requestPeek("a", rect(10));
    // Still dwelling: no card, nothing to have moved from.
    expect(peekMoved(rect(500))).toBe(false);
    vi.advanceTimersByTime(300);
    expect(peekMoved(rect(10))).toBe(false);
    expect(peekMoved(rect(11))).toBe(false);
    expect(peekMoved(rect(10.9))).toBe(false);
    expect(peekMoved(rect(11.5))).toBe(true);
    expect(peekMoved(rect(8))).toBe(true);
    expect(peekMoved({ ...rect(10), right: 230 })).toBe(true);
    expect(peekMoved({ ...rect(10), left: -5 })).toBe(true);
  });

  it("movePeek re-anchors the showing card and keeps its terminal, side and hide timing", () => {
    requestPeek("a", rect(10), "below");
    vi.advanceTimersByTime(300);
    movePeek(rect(90));
    expect(peekTarget()).toEqual({ termId: "a", rect: rect(90), side: "below" });
    expect(peekMoved(rect(90))).toBe(false);
    // A leave that was already counting down still hides it on time.
    cancelPeek("a");
    vi.advanceTimersByTime(60);
    movePeek(rect(120));
    expect(peekTarget()?.rect).toEqual(rect(120));
    vi.advanceTimersByTime(60);
    expect(peekTarget()).toBeNull();
    // With no card there is nothing to move.
    movePeek(rect(300));
    expect(peekTarget()).toBeNull();
  });

  it("with a trigger element, the anchor box is the trigger's box when the dwell ends", () => {
    let box = rect(10);
    const el = { isConnected: true, getBoundingClientRect: () => box } as unknown as Element;
    requestPeek("a", box, "below", el);
    // The page scrolls while the pointer rests: the trigger is somewhere else when the card appears.
    box = rect(250);
    vi.advanceTimersByTime(300);
    expect(peekTarget()).toEqual({ termId: "a", rect: rect(250), side: "below", anchor: el });
  });

  it("a trigger element that left the document keeps the box it was asked with", () => {
    const el = { isConnected: false, getBoundingClientRect: () => rect(999) } as unknown as Element;
    requestPeek("a", rect(10), "right", el);
    vi.advanceTimersByTime(300);
    expect(peekTarget()?.rect).toEqual(rect(10));
  });

  it("after a dismissal another terminal's trigger still works, with a fresh dwell", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    dismissPeek();
    requestPeek("b", rect(60));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("b");
  });
});
