// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";

const measure = vi.fn();
const sizes: number[] = [];
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: (o: { estimateSize: (i: number) => number }) => {
    sizes.push(o.estimateSize(0));
    return { measure, range: null, getVirtualItems: () => [], getTotalSize: () => 0, scrollToIndex: () => {} };
  },
}));
// the grid also needs a ResizeObserver (jsdom has none)
vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });

import VirtualGrid, { DESKTOP_ROW_STRIDE, PHONE_ROW_STRIDE } from "./VirtualGrid";

afterEach(cleanup);

describe("VirtualGrid across the phone breakpoint", () => {
  it("re-measures when the media query flips while mounted, and the stride follows", () => {
    let listener: (() => void) | null = null;
    const mql = {
      matches: true,
      media: "",
      addEventListener: (_: string, f: () => void) => (listener = f),
      removeEventListener: () => {},
    };
    vi.stubGlobal("matchMedia", () => mql);
    render(<VirtualGrid docs={[]} kb="canon" progress={new Map()} />);
    expect(sizes.at(-1)).toBe(PHONE_ROW_STRIDE);
    measure.mockClear();
    mql.matches = false;
    act(() => listener?.());
    expect(sizes.at(-1)).toBe(DESKTOP_ROW_STRIDE);
    expect(measure).toHaveBeenCalled();
  });
});
