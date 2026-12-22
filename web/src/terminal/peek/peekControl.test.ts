// TERMUI — peekControl: the timing rules of the peek card, on fake timers.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetPeekControl,
  cancelPeek,
  dismissPeek,
  hidePeek,
  holdPeek,
  movePeek,
  PEEK_HIDE_MS,
  PEEK_SWAP_MS,
  peekMoved,
  peekTarget,
  releasePeek,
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

  it("hides after the grace once the trigger is left, not before", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS - 1);
    expect(shown()).toBe("a");
    vi.advanceTimersByTime(1);
    expect(peekTarget()).toBeNull();
  });

  it("the pointer can cross from the trigger onto the card: the card holds itself open", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    const before = peekTarget();
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS - 1);
    holdPeek();
    vi.advanceTimersByTime(10_000);
    expect(peekTarget()).toBe(before);
  });

  it("leaving the card too hides it after the grace; coming back to the trigger in time keeps it", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    holdPeek();
    releasePeek();
    vi.advanceTimersByTime(PEEK_HIDE_MS - 1);
    expect(shown()).toBe("a");
    // Back from the card onto the trigger, across the gap.
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(10_000);
    expect(shown()).toBe("a");
    // Leaving both: gone after the grace.
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS);
    expect(peekTarget()).toBeNull();
  });

  it("a card is held by its trigger and by itself: it stays until the last of the two lets go", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    // Keyboard focus stays on the row while the pointer wanders over the card and off again.
    holdPeek();
    releasePeek();
    vi.advanceTimersByTime(10_000);
    expect(shown()).toBe("a");
    // The other order: focus leaves the row while the pointer rests on the card.
    holdPeek();
    cancelPeek("a");
    vi.advanceTimersByTime(10_000);
    expect(shown()).toBe("a");
    releasePeek();
    vi.advanceTimersByTime(PEEK_HIDE_MS);
    expect(peekTarget()).toBeNull();
  });

  it("holding with no card showing does nothing, and a new card never inherits a hold", () => {
    holdPeek();
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS);
    expect(peekTarget()).toBeNull();
    // `b` takes over while the pointer was on `a`'s card: nobody is on `b`'s card yet.
    requestPeek("a", rect(10));
    holdPeek();
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(PEEK_SWAP_MS);
    expect(shown()).toBe("b");
    cancelPeek("b");
    vi.advanceTimersByTime(PEEK_HIDE_MS);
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

  it("while a card shows, the next trigger takes over after a short rest, with no gap and one target", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS - 10);
    requestPeek("b", rect(60));
    // `a` stays up meanwhile, past the moment its own grace would have ended.
    vi.advanceTimersByTime(PEEK_SWAP_MS - 1);
    expect(shown()).toBe("a");
    vi.advanceTimersByTime(1);
    expect(peekTarget()).toEqual({ termId: "b", rect: rect(60), side: "right" });
    // The hide that leaving `a` started must not take `b` down.
    vi.advanceTimersByTime(1000);
    expect(shown()).toBe("b");
  });

  it("a sliver of the next row crossed on the way to the card does not take the card away", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    // Leave `a`, brush `b`, land on `a`'s card.
    cancelPeek("a");
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(PEEK_SWAP_MS - 1);
    cancelPeek("b");
    holdPeek();
    vi.advanceTimersByTime(10_000);
    expect(shown()).toBe("a");
  });

  it("reaching the card drops a takeover even when the other trigger's leave never arrives", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    requestPeek("b", rect(60));
    holdPeek();
    vi.advanceTimersByTime(10_000);
    expect(shown()).toBe("a");
  });

  it("brushing another trigger and leaving it for nothing still lets the showing card hide", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(PEEK_SWAP_MS - 1);
    cancelPeek("b");
    vi.advanceTimersByTime(PEEK_HIDE_MS - 1);
    expect(shown()).toBe("a");
    vi.advanceTimersByTime(1);
    expect(peekTarget()).toBeNull();
  });

  it("a late leave from the old trigger does not hide the new card", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    requestPeek("b", rect(60));
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_SWAP_MS);
    expect(shown()).toBe("b");
    cancelPeek("a");
    vi.advanceTimersByTime(1000);
    expect(shown()).toBe("b");
  });

  it("a card hidden less than 250 ms ago makes the next one instant; later it dwells again", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS);
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(249);
    requestPeek("b", rect(60));
    expect(shown()).toBe("b");

    cancelPeek("b");
    vi.advanceTimersByTime(PEEK_HIDE_MS + 250);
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
    vi.advanceTimersByTime(PEEK_HIDE_MS);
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

  it("a card dismissed with the pointer on the card silences nothing: its row shows it again the first time", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    // From the row onto the card, then Escape.
    cancelPeek("a");
    holdPeek();
    dismissPeek();
    expect(peekTarget()).toBeNull();
    // Back on the row: no leave of it will ever come first, so it must not be waiting for one.
    requestPeek("a", rect(10));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("a");
  });

  it("a dismissal with a takeover waiting silences the trigger the pointer rests on, not the one already left", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    requestPeek("b", rect(60));
    dismissPeek();
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
    // Still on `b`: quiet. `a` was left before the dismissal: free.
    requestPeek("b", rect(60));
    vi.advanceTimersByTime(1000);
    expect(peekTarget()).toBeNull();
    cancelPeek("b");
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("a");
  });

  it("a dismissal is never warm, whoever held the card", () => {
    requestPeek("a", rect(10));
    vi.advanceTimersByTime(300);
    cancelPeek("a");
    vi.advanceTimersByTime(PEEK_HIDE_MS);
    // `b` shows at once (warm), the pointer moves onto its card, Escape.
    requestPeek("b", rect(60));
    expect(shown()).toBe("b");
    cancelPeek("b");
    holdPeek();
    dismissPeek();
    requestPeek("c", rect(110));
    expect(peekTarget()).toBeNull();
    vi.advanceTimersByTime(300);
    expect(shown()).toBe("c");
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
    vi.advanceTimersByTime(PEEK_HIDE_MS / 2);
    movePeek(rect(120));
    expect(peekTarget()?.rect).toEqual(rect(120));
    vi.advanceTimersByTime(PEEK_HIDE_MS / 2);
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
