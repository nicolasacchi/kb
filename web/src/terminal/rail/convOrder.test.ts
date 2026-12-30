// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { CONV_ORDER_KEY, edgeOf, inOrder, readConvOrder, setConvOrder, useConvOrder } from "./convOrder";
import { mkRows } from "./convServer.testkit";

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  setConvOrder("newest");
});

describe("inOrder", () => {
  it("turns the rows over for the newest first and leaves the held ones as they are", () => {
    const held = mkRows(4);
    const ids = held.map((r) => r.id);
    expect(inOrder(held, "newest").map((r) => r.n)).toEqual([12, 9, 6, 3]);
    expect(held.map((r) => r.id)).toEqual(ids);
    expect(inOrder(held, "oldest")).toBe(held);
  });

  it("what has no place in time stays last in both orders", () => {
    const hits = [{ n: 3 }, { n: 9 }, { n: null }];
    expect(inOrder(hits, "newest")).toEqual([{ n: 9 }, { n: 3 }, { n: null }]);
    expect(inOrder(hits, "oldest")).toEqual(hits);
  });
});

it("edgeOf: each end of the conversation in each order", () => {
  expect(edgeOf("newest", "newest")).toBe("top");
  expect(edgeOf("oldest", "newest")).toBe("bottom");
  expect(edgeOf("newest", "oldest")).toBe("bottom");
  expect(edgeOf("oldest", "oldest")).toBe("top");
});

describe("the choice of this browser", () => {
  it("is newest first while nothing, or nothing known, is stored", () => {
    expect(readConvOrder()).toBe("newest");
    localStorage.setItem(CONV_ORDER_KEY, "sideways");
    expect(readConvOrder()).toBe("newest");
  });

  it("oldest first is stored; going back stores nothing; every reader hears of it", () => {
    const a = renderHook(() => useConvOrder());
    const b = renderHook(() => useConvOrder());
    act(() => setConvOrder("oldest"));
    expect(localStorage.getItem(CONV_ORDER_KEY)).toBe("oldest");
    expect([a.result.current, b.result.current]).toEqual(["oldest", "oldest"]);
    act(() => setConvOrder("newest"));
    expect(localStorage.getItem(CONV_ORDER_KEY)).toBeNull();
    expect([a.result.current, b.result.current]).toEqual(["newest", "newest"]);
  });

  it("another tab's choice is taken over", () => {
    const { result } = renderHook(() => useConvOrder());
    localStorage.setItem(CONV_ORDER_KEY, "oldest");
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: CONV_ORDER_KEY })));
    expect(result.current).toBe("oldest");
  });

  it("a storage that refuses keeps the choice for this page", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    setConvOrder("oldest");
    expect(readConvOrder()).toBe("oldest");
  });
});
