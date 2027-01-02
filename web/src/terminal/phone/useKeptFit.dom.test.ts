// @vitest-environment jsdom
// The kept fit: one look after every change, one take when a column is cut, and never a tug of war.

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ELSEWHERE_OWNER, WEB_OWNER } from "../gridOwner";
import { KEPT_RETRY_MS, KEPT_SETTLE_MS, KEPT_SHORT_MS, useKeptFit, type KeptFitArgs } from "./useKeptFit";

const WIDTH = 393;
let visibility: DocumentVisibilityState = "visible";
let owner: string | null | undefined = WEB_OWNER;
let font = 12;
let width = WIDTH;
let height = 800;
const readOwner = vi.fn(async () => owner);
const take = vi.fn(async () => true);

beforeEach(() => {
  vi.useFakeTimers();
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  owner = WEB_OWNER;
  font = 12;
  width = WIDTH;
  height = 800;
  readOwner.mockClear();
  take.mockReset();
  take.mockImplementation(async () => true);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (document as unknown as Record<string, unknown>).visibilityState;
});

const args = (over: Partial<KeptFitArgs> = {}): KeptFitArgs => ({
  termId: "t1",
  kept: { width: WIDTH, height: 800 },
  live: true,
  grid: { cols: 54, rows: 47 },
  view: { box: `${width}@1`, font, height },
  owner,
  measure: () => ({ visibleWidth: width, visibleHeight: height, cell: { w: font * 0.6, h: 17, dpr: 1 } }),
  readOwner,
  take,
  ...over,
});
const settle = () => act(() => vi.advanceTimersByTimeAsync(KEPT_SETTLE_MS + 10));
const show = (v: DocumentVisibilityState) =>
  act(() => {
    visibility = v;
    document.dispatchEvent(new Event("visibilitychange"));
  });
const WIDE = { cols: 60, rows: 50 };

describe("useKeptFit", () => {
  it("a grid that is whole asks for nothing: no take, and no read of the list", async () => {
    renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args() });
    await settle();
    await show("hidden");
    await show("visible");
    await settle();
    expect(readOwner).not.toHaveBeenCalled();
    expect(take).not.toHaveBeenCalled();
  });

  it("back from another app on a grid that another client left wider: one take, once the page is shown and live", async () => {
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args() });
    await settle();
    await show("hidden");
    h.rerender(args({ live: false }));
    h.rerender(args({ grid: WIDE, live: false }));
    await settle();
    expect(take).not.toHaveBeenCalled();
    await show("visible");
    h.rerender(args({ grid: WIDE }));
    await settle();
    expect(take.mock.calls).toEqual([[{ cols: 54, rows: 47 }, WEB_OWNER, null]]);
  });

  it("a grid that comes back after the take is not answered again, until the page is shown again", async () => {
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE }) });
    await settle();
    for (let i = 0; i < 3; i += 1) {
      h.rerender(args());
      await settle();
      h.rerender(args({ grid: WIDE }));
      await settle();
    }
    expect(take).toHaveBeenCalledTimes(1);
    await show("hidden");
    await show("visible");
    await settle();
    expect(take).toHaveBeenCalledTimes(2);
  });

  it.each([["another browser", ELSEWHERE_OWNER], ["a local attach", "local:9"], ["another owner", "desk-1"], ["nobody can say who", undefined]])(
    "leaves the grid alone while it is held by %s, and takes it once that is over",
    async (_who, who) => {
      owner = who;
      const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE }) });
      await settle();
      expect(readOwner).toHaveBeenCalledTimes(1);
      expect(take).not.toHaveBeenCalled();
      owner = null;
      h.rerender(args({ grid: WIDE }));
      await settle();
      expect(take).toHaveBeenCalledTimes(1);
    },
  );

  it("another text size takes the grid at it, larger and back, once the fingers have stopped", async () => {
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args() });
    await settle();
    for (font of [13, 14]) h.rerender(args());
    await settle();
    expect(take.mock.calls.map((c) => (c as unknown as [{ cols: number }])[0].cols)).toEqual([46]);
    font = 12;
    h.rerender(args({ grid: { cols: 46, rows: 47 } }));
    await settle();
    expect(take.mock.calls.map((c) => (c as unknown as [{ cols: number }])[0].cols)).toEqual([46, 54]);
  });

  it("turning the phone to a narrower view takes the grid; to a wider one it does not", async () => {
    width = 851;
    height = 360;
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args() });
    await settle();
    expect(take).not.toHaveBeenCalled();
    h.rerender(args({ grid: { cols: 118, rows: 20 } }));
    await settle();
    expect(take).not.toHaveBeenCalled();
    width = WIDTH;
    height = 800;
    h.rerender(args({ grid: { cols: 118, rows: 20 } }));
    await settle();
    expect(take).toHaveBeenCalledTimes(1);
  });

  it("a take that failed, or a list that could not be read, is tried once more and no further", async () => {
    take.mockImplementation(async () => false);
    renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE }) });
    await settle();
    expect(take).toHaveBeenCalledTimes(1);
    for (let i = 0; i < 3; i += 1) await act(() => vi.advanceTimersByTimeAsync(KEPT_RETRY_MS + 10));
    expect(take).toHaveBeenCalledTimes(2);
  });

  it("a view of another width than the fit's has its own height, and it is remembered with the take", async () => {
    const turned = { width: 800, height: 300 };
    renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE, kept: turned }) });
    await settle();
    expect(take.mock.calls).toEqual([[{ cols: 54, rows: 47 }, WEB_OWNER, { width: WIDTH, height: 800 }]]);
  });

  it("fitted with the keyboard up: the whole height is taken once it is down, and the keyboard takes nothing back", async () => {
    height = 400;
    const fitted = { grid: { cols: 54, rows: 23 }, kept: { width: WIDTH, height: 400 } };
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args(fitted) });
    await settle();
    expect(take).not.toHaveBeenCalled();
    height = 800;
    h.rerender(args(fitted));
    await settle();
    expect(take.mock.calls).toEqual([[{ cols: 54, rows: 47 }, WEB_OWNER, { width: WIDTH, height: 800 }]]);
    for (height of [400, 800]) {
      h.rerender(args());
      await settle();
    }
    expect(take).toHaveBeenCalledTimes(1);
  });

  it("a second failure has a second try of its own, and a small change does not use it up", async () => {
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args() });
    await settle();
    for (const cols of [60, 70]) {
      take.mockClear();
      take.mockImplementationOnce(async () => false);
      h.rerender(args({ grid: { cols, rows: 50 } }));
      await settle();
      expect(take).toHaveBeenCalledTimes(1);
      await act(() => vi.advanceTimersByTimeAsync(KEPT_RETRY_MS));
      expect(take).toHaveBeenCalledTimes(2);
      h.rerender(args());
      await settle();
    }
  });

  it("a view that stays short with no keyboard on it (split screen) is as high as it is, after a while", async () => {
    height = 350;
    renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE }) });
    await settle();
    expect(take).not.toHaveBeenCalled();
    await act(() => vi.advanceTimersByTimeAsync(KEPT_SHORT_MS));
    expect(take.mock.calls).toEqual([[{ cols: 54, rows: 20 }, WEB_OWNER, { width: WIDTH, height: 350 }]]);
  });

  it("does nothing for a terminal this phone did not fit, and nothing after it is gone", async () => {
    const h = renderHook((a: KeptFitArgs) => useKeptFit(a), { initialProps: args({ grid: WIDE, kept: null }) });
    await settle();
    h.rerender(args({ grid: WIDE }));
    h.unmount();
    await settle();
    expect(readOwner).not.toHaveBeenCalled();
  });
});
