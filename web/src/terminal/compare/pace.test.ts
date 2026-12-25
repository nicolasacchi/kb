// One timer for all columns, and none without one. Scrolling together.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createPace } from "./pace";
import { scrollTogether } from "./together";

describe("createPace", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("window", globalThis);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("polls each at its own pace with one timer, and stops with the last", () => {
    const pace = createPace();
    const slow = vi.fn();
    const fast = vi.fn();
    expect(vi.getTimerCount()).toBe(0);
    const leaveSlow = pace(3_000, slow);
    vi.advanceTimersByTime(3_000);
    expect(slow).toHaveBeenCalledTimes(1);
    const leaveFast = pace(1_000, fast);
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(3_000);
    expect([slow.mock.calls.length, fast.mock.calls.length]).toEqual([2, 3]);
    leaveFast();
    vi.advanceTimersByTime(3_000);
    expect([slow.mock.calls.length, fast.mock.calls.length]).toEqual([3, 3]);
    leaveSlow();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("scrollTogether", () => {
  /** A box that scrolls no further than `max`. */
  const box = (max: number): HTMLElement => {
    let top = 0;
    return {
      get scrollTop() {
        return top;
      },
      set scrollTop(v: number) {
        top = Math.max(0, Math.min(max, v));
      },
    } as unknown as HTMLElement;
  };

  it("the others go where the scrolled one is; a short one waits at its end and does not pull the long one back", () => {
    const [long, short] = [box(1_000), box(200)];
    const all = [long, short];
    const follow = scrollTogether();
    long.scrollTop = 600;
    follow(long, all);
    expect(short.scrollTop).toBe(200);
    // The event of the move that was made here.
    follow(short, all);
    expect(long.scrollTop).toBe(600);
    // The reader's own.
    short.scrollTop = 50;
    follow(short, all);
    expect(long.scrollTop).toBe(50);
  });
});
