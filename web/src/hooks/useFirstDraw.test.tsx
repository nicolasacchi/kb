// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { FIRST_DRAW_WAIT_MS, useFirstDraw } from "./useFirstDraw";

describe("useFirstDraw", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });
  const start = (list: boolean, above: boolean) =>
    renderHook(({ l, a }) => useFirstDraw(l, a), { initialProps: { l: list, a: above } });

  it("the part above does not come alone, before the list", () => {
    const h = start(true, true);
    h.rerender({ l: true, a: false });
    act(() => vi.advanceTimersByTime(10 * FIRST_DRAW_WAIT_MS));
    expect(h.result.current).toBe(true);
    h.rerender({ l: false, a: false });
    expect(h.result.current).toBe(false);
  });

  it("a list that is there does not wait for ever", () => {
    const h = start(true, true);
    h.rerender({ l: false, a: true });
    expect(h.result.current).toBe(true);
    act(() => vi.advanceTimersByTime(FIRST_DRAW_WAIT_MS));
    expect(h.result.current).toBe(false);
  });

  it("holds nothing back later, when a filter loads the list again", () => {
    const h = start(false, false);
    expect(h.result.current).toBe(false);
    act(() => vi.advanceTimersByTime(1));
    h.rerender({ l: true, a: false });
    expect(h.result.current).toBe(false);
  });
});
