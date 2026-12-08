// PHUI-TERM - the phone-local action registry the More sheet reads: a tiny external store, no persistence.

import { describe, expect, it, vi } from "vitest";
import { createMoreActions } from "./moreActions";

describe("createMoreActions", () => {
  it("starts empty and hands the same snapshot back until something changes", () => {
    const s = createMoreActions();
    expect(s.get()).toEqual({});
    expect(s.get()).toBe(s.get());
  });

  it("set registers, replaces and unregisters, and each real change notifies once with a NEW snapshot", () => {
    const s = createMoreActions();
    const cb = vi.fn();
    s.subscribe(cb);
    const before = s.get();
    const run = vi.fn();
    s.set("commands", run);
    expect(cb).toHaveBeenCalledTimes(1);
    expect(s.get()).not.toBe(before);
    expect(s.get().commands).toBe(run);
    // The same handler again is not a change.
    s.set("commands", run);
    expect(cb).toHaveBeenCalledTimes(1);
    s.set("commands", undefined);
    expect(cb).toHaveBeenCalledTimes(2);
    expect("commands" in s.get()).toBe(false);
    // Unregistering what is not there is not a change either.
    s.set("commands", undefined);
    expect(cb).toHaveBeenCalledTimes(2);
  });

  it("keeps the owners apart: grid, commands and replies do not touch each other", () => {
    const s = createMoreActions();
    const grid = { fit: vi.fn(), release: null, busy: false };
    s.set("grid", grid);
    s.set("replies", vi.fn());
    s.set("commands", vi.fn());
    s.set("replies", undefined);
    expect(s.get().grid).toBe(grid);
    expect(s.get().commands).toBeDefined();
    expect(s.get().replies).toBeUndefined();
  });

  it("an unsubscribed listener is never called again, and a store holds no state across instances", () => {
    const a = createMoreActions();
    const b = createMoreActions();
    const cb = vi.fn();
    const off = a.subscribe(cb);
    off();
    a.set("commands", vi.fn());
    expect(cb).not.toHaveBeenCalled();
    expect(b.get()).toEqual({});
  });
});
