// @vitest-environment jsdom
//
// The reading summary keeps its own fetch (it is not in the query cache), so it
// keeps the hidden-tab rule itself.
import { act, cleanup, renderHook } from "@testing-library/react";
import { focusManager } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  recorded: null as null | ((p: Record<string, unknown>) => void),
  read: vi.fn(),
}));
vi.mock("../api/sse", () => ({
  sse: {
    subscribeEvent: (_type: string, fn: (p: Record<string, unknown>) => void) => {
      h.recorded = fn;
      return () => {
        h.recorded = null;
      };
    },
    onResync: () => () => {},
  },
}));
vi.mock("../api/reading", () => ({ fetchReading: (...a: unknown[]) => h.read(...a) }));

import { useReading } from "./useReading";

afterEach(() => {
  cleanup();
  focusManager.setFocused(undefined);
});

describe("useReading", () => {
  it("reloads per visit while visible, and once on return after any number while hidden", async () => {
    h.read.mockResolvedValue({ sections: [] });
    renderHook(() => useReading("demo", "a"));
    await act(async () => {});
    expect(h.read).toHaveBeenCalledTimes(1);

    await act(async () => h.recorded?.({ kb: "demo" }));
    expect(h.read).toHaveBeenCalledTimes(2);

    focusManager.setFocused(false);
    await act(async () => {
      h.recorded?.({ kb: "demo" });
      h.recorded?.({ kb: "demo" });
    });
    expect(h.read).toHaveBeenCalledTimes(2);
    await act(async () => focusManager.setFocused(true));
    expect(h.read).toHaveBeenCalledTimes(3);
  });

  it("an unmounted reader does not reload on return", async () => {
    h.read.mockResolvedValue({ sections: [] });
    const { unmount } = renderHook(() => useReading("demo", "a"));
    await act(async () => {});
    const before = h.read.mock.calls.length;
    focusManager.setFocused(false);
    h.recorded?.({ kb: "demo" });
    unmount();
    focusManager.setFocused(true);
    expect(h.read).toHaveBeenCalledTimes(before);
  });
});
