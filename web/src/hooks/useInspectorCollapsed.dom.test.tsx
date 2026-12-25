// @vitest-environment jsdom
//
// The reader's dock starts as its icon rail in a narrow window, open in a wide
// one, and each keeps its own choice.
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { DOCK_NARROW_MAX, useInspectorCollapsed } from "./useInspectorCollapsed";

let width = 1440;
const changed = new Set<() => void>();

beforeEach(() => {
  localStorage.clear();
  changed.clear();
  width = 1440;
  window.matchMedia = ((q: string) => ({
    get matches() {
      return width <= Number(/max-width: (\d+)px/.exec(q)?.[1] ?? 0);
    },
    media: q,
    addEventListener: (_: string, cb: () => void) => void changed.add(cb),
    removeEventListener: (_: string, cb: () => void) => void changed.delete(cb),
  })) as unknown as typeof window.matchMedia;
});
afterEach(cleanup);

const resize = (px: number) =>
  act(() => {
    width = px;
    for (const cb of [...changed]) cb();
  });

describe("useInspectorCollapsed", () => {
  it("is open in a wide window and the rail in a narrow one, each with its own memory", () => {
    const { result } = renderHook(() => useInspectorCollapsed("detail"));
    expect(result.current.collapsed).toBe(false);
    resize(DOCK_NARROW_MAX);
    expect(result.current.collapsed).toBe(true);
    act(() => result.current.setCollapsed(false));
    expect(result.current.collapsed).toBe(false);
    resize(1440);
    act(() => result.current.toggle());
    expect(result.current.collapsed).toBe(true);
    resize(1000);
    expect(result.current.collapsed).toBe(false);
  });

  it("two users of one surface agree", () => {
    const a = renderHook(() => useInspectorCollapsed("detail"));
    const b = renderHook(() => useInspectorCollapsed("detail"));
    act(() => a.result.current.toggle());
    expect(b.result.current.collapsed).toBe(true);
  });

  it("leaves other surfaces open in a narrow window", () => {
    width = 1000;
    const { result } = renderHook(() => useInspectorCollapsed("atlas"));
    expect(result.current.collapsed).toBe(false);
  });
});
