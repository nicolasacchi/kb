import { describe, expect, it, vi } from "vitest";
import { announceLayout, onLayout } from "./layoutSignal";

describe("layoutSignal", () => {
  it("an announce reaches every listener with its cause, and only while it listens", () => {
    const a = vi.fn();
    const b = vi.fn();
    const stopA = onLayout(a);
    const stopB = onLayout(b);
    announceLayout("right-panel");
    stopA();
    announceLayout("left-column");
    stopB();
    announceLayout("right-panel");
    expect(a.mock.calls).toEqual([["right-panel"]]);
    expect(b.mock.calls).toEqual([["right-panel"], ["left-column"]]);
  });

  it("an announce about one terminal says which", () => {
    const a = vi.fn();
    const stop = onLayout(a);
    announceLayout("reader", "t1");
    announceLayout("panes");
    stop();
    expect(a.mock.calls).toEqual([["reader", "t1"], ["panes"]]);
  });

  it("nothing is remembered: a listener that arrives after an announce does not hear it", () => {
    announceLayout("right-panel");
    const late = vi.fn();
    const stop = onLayout(late);
    expect(late).not.toHaveBeenCalled();
    stop();
  });

  it("a listener that stops listening while being told does not break the others", () => {
    const seen: string[] = [];
    const stopFirst = onLayout(() => {
      seen.push("first");
      stopFirst();
    });
    const stopSecond = onLayout(() => seen.push("second"));
    announceLayout("left-column");
    announceLayout("left-column");
    stopSecond();
    expect(seen).toEqual(["first", "second", "second"]);
  });
});
