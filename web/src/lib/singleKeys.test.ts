// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SINGLE_KEYS_KEY,
  getSingleKeys,
  resetSingleKeysForTest,
  setSingleKeys,
  useSingleKeyGate,
  useSingleKeysPref,
} from "./singleKeys";

beforeEach(() => {
  window.localStorage.clear();
  resetSingleKeysForTest();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  resetSingleKeysForTest();
});

describe("the single-key preference", () => {
  it("is on by default, stores only an explicit off, and drops the key when turned on again", () => {
    const { result } = renderHook(() => useSingleKeysPref());
    expect(result.current[0]).toBe(true);
    act(() => result.current[1](false));
    expect(result.current[0]).toBe(false);
    expect(window.localStorage.getItem(SINGLE_KEYS_KEY)).toBe("off");
    act(() => result.current[1](true));
    expect(result.current[0]).toBe(true);
    expect(window.localStorage.getItem(SINGLE_KEYS_KEY)).toBeNull();
  });

  it("reads an unknown stored value as on", () => {
    window.localStorage.setItem(SINGLE_KEYS_KEY, "0");
    expect(getSingleKeys()).toBe(true);
  });

  it("keeps the choice in memory when storage throws", () => {
    const boom = (): never => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    expect(getSingleKeys()).toBe(true);
    expect(() => setSingleKeys(false)).not.toThrow();
    expect(getSingleKeys()).toBe(false);
  });
});

describe("the gate", () => {
  function reaches(target: EventTarget, init: KeyboardEventInit): { document: boolean; window: boolean; prevented: boolean } {
    const seen = { document: false, window: false };
    const onDoc = (): void => void (seen.document = true);
    const onWin = (): void => void (seen.window = true);
    document.addEventListener("keydown", onDoc);
    window.addEventListener("keydown", onWin);
    const e = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(e);
    document.removeEventListener("keydown", onDoc);
    window.removeEventListener("keydown", onWin);
    return { ...seen, prevented: e.defaultPrevented };
  }

  it("lets everything through while on", () => {
    renderHook(() => useSingleKeyGate());
    expect(reaches(document.body, { key: "n" })).toEqual({ document: true, window: true, prevented: false });
  });

  it.each(["n", "N", "]", "?", "/", "5"])("off: %s reaches no document or window listener, and is not prevented", (key) => {
    renderHook(() => useSingleKeyGate());
    act(() => setSingleKeys(false));
    expect(reaches(document.body, { key })).toEqual({ document: false, window: false, prevented: false });
  });

  it.each<KeyboardEventInit>([
    { key: "k", ctrlKey: true },
    { key: "k", metaKey: true },
    { key: "n", altKey: true },
    { key: "Escape" },
    { key: "Enter" },
    { key: "Tab" },
    { key: "ArrowDown" },
    { key: "F6" },
  ])("off: %o still reaches both", (init) => {
    renderHook(() => useSingleKeyGate());
    act(() => setSingleKeys(false));
    expect(reaches(document.body, init)).toEqual({ document: true, window: true, prevented: false });
  });

  it("follows a change made in another tab", () => {
    renderHook(() => useSingleKeyGate());
    const fromOtherTab = (value: string | null): void => {
      if (value === null) window.localStorage.removeItem(SINGLE_KEYS_KEY);
      else window.localStorage.setItem(SINGLE_KEYS_KEY, value);
      act(() => void window.dispatchEvent(new StorageEvent("storage", { key: SINGLE_KEYS_KEY, newValue: value })));
    };
    fromOtherTab("off");
    expect(reaches(document.body, { key: "n" }).window).toBe(false);
    fromOtherTab(null);
    expect(reaches(document.body, { key: "n" }).window).toBe(true);
  });
});
