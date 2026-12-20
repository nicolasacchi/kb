// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import type { SnoozeEntry } from "./snooze";
import {
  __resetSnoozes,
  addSnooze,
  MAX_SNOOZES,
  peekSnoozes,
  pruneSnoozes,
  removeSnooze,
  SNOOZE_KEY,
  useSnoozes,
} from "./snoozeStore";

const e = (sid: string, o: Partial<SnoozeEntry> = {}): SnoozeEntry => ({
  sid,
  until: 2_000_000_000_000,
  wake: "time",
  baseline: "[]",
  at: 1_000_000_000_000,
  ...o,
});

beforeEach(() => {
  localStorage.clear();
  __resetSnoozes();
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("snoozeStore", () => {
  it("persists to localStorage and survives a cold read", () => {
    addSnooze(e("a"));
    addSnooze(e("b", { until: null, wake: "change" }));
    expect(JSON.parse(localStorage.getItem(SNOOZE_KEY) ?? "[]")).toHaveLength(2);
    __resetSnoozes();
    expect(peekSnoozes().map((x) => x.sid)).toEqual(["a", "b"]);
    expect(peekSnoozes()[1].until).toBeNull();
  });

  it("re-snoozing a session replaces its entry", () => {
    addSnooze(e("a", { at: 1 }));
    addSnooze(e("a", { at: 2 }));
    expect(peekSnoozes()).toHaveLength(1);
    expect(peekSnoozes()[0].at).toBe(2);
  });

  it("is bounded: the oldest set is evicted past MAX_SNOOZES", () => {
    for (let i = 0; i < MAX_SNOOZES + 5; i++) addSnooze(e(`s${i}`));
    const sids = peekSnoozes().map((x) => x.sid);
    expect(sids).toHaveLength(MAX_SNOOZES);
    expect(sids[0]).toBe("s5");
    expect(sids[sids.length - 1]).toBe(`s${MAX_SNOOZES + 4}`);
  });

  it("corrupt JSON and malformed entries degrade to none", () => {
    localStorage.setItem(SNOOZE_KEY, "{not json");
    __resetSnoozes();
    expect(peekSnoozes()).toEqual([]);
    localStorage.setItem(SNOOZE_KEY, JSON.stringify([{ sid: 5 }, null, "x", { sid: "ok", until: "soon", wake: "time", baseline: "", at: 1 }]));
    __resetSnoozes();
    expect(peekSnoozes()).toEqual([]);
  });

  it("a throwing storage never throws and the snooze still holds in memory", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    expect(() => addSnooze(e("a"))).not.toThrow();
    expect(peekSnoozes().map((x) => x.sid)).toEqual(["a"]);
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    __resetSnoozes();
    expect(peekSnoozes()).toEqual([]);
  });

  it("the sid grammar refuses odd ids", () => {
    addSnooze(e("../x"));
    addSnooze(e(""));
    addSnooze(e("has space"));
    addSnooze(e("<img>"));
    expect(peekSnoozes()).toEqual([]);
    addSnooze(e("0190a1b2-c3d4"));
    expect(peekSnoozes()).toHaveLength(1);
  });

  it("removeSnooze and pruneSnoozes drop entries; a no-change prune keeps the snapshot", () => {
    addSnooze(e("a"));
    addSnooze(e("b"));
    const before = peekSnoozes();
    pruneSnoozes(() => true);
    expect(peekSnoozes()).toBe(before);
    pruneSnoozes((x) => x.sid !== "a");
    expect(peekSnoozes().map((x) => x.sid)).toEqual(["b"]);
    removeSnooze("b");
    expect(peekSnoozes()).toEqual([]);
    expect(localStorage.getItem(SNOOZE_KEY)).toBeNull();
  });

  it("another tab's write arrives through the storage event", () => {
    const { result } = renderHook(() => useSnoozes());
    expect(result.current).toEqual([]);
    act(() => {
      localStorage.setItem(SNOOZE_KEY, JSON.stringify([e("z")]));
      window.dispatchEvent(new StorageEvent("storage", { key: SNOOZE_KEY }));
    });
    expect(result.current.map((x) => x.sid)).toEqual(["z"]);
    act(() => addSnooze(e("y")));
    expect(result.current.map((x) => x.sid)).toEqual(["z", "y"]);
  });
});
