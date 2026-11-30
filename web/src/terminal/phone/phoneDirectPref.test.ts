// @vitest-environment jsdom
// PHINPREF - the reactive phone-direct pref store.

import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PHONE_DIRECT_KEY } from "./inputProxy";
import { getPhoneDirectPref, resetPhoneDirectPrefForTest, setPhoneDirectPref, usePhoneDirectPref } from "./phoneDirectPref";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState(null, "", "/");
  resetPhoneDirectPrefForTest();
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  resetPhoneDirectPrefForTest();
});

function probe() {
  const seen: boolean[] = [];
  let set: (on: boolean) => void = () => undefined;
  function P() {
    const [on, s] = usePhoneDirectPref();
    seen.push(on);
    set = s;
    return null;
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(createElement(P)));
  return { seen, set: (on: boolean) => act(() => set(on)), unmount: () => act(() => root.unmount()) };
}

describe("usePhoneDirectPref", () => {
  it("round-trips: default off, set on writes the key, set off removes it", () => {
    const p = probe();
    expect(p.seen.at(-1)).toBe(false);
    p.set(true);
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("1");
    p.set(false);
    expect(p.seen.at(-1)).toBe(false);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    p.unmount();
  });

  it("?direct=1 seeds the value, persists it and is stripped from the URL", () => {
    window.history.replaceState({ k: 1 }, "", "/terminals/abcd?direct=1&x=2#h");
    const p = probe();
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("1");
    expect(window.location.search).toBe("?x=2");
    expect(window.location.hash).toBe("#h");
    expect(window.history.state).toEqual({ k: 1 });
    p.unmount();
  });

  it("set(false) after ?direct=1 keeps it off across a re-seed (the param is gone)", () => {
    window.history.replaceState(null, "", "/?direct=1");
    const p = probe();
    p.set(false);
    p.unmount();
    expect(getPhoneDirectPref()).toBe(false);
    expect(window.location.search).toBe("");
  });

  it("?direct=0 forgets a remembered pref", () => {
    window.localStorage.setItem(PHONE_DIRECT_KEY, "1");
    window.history.replaceState(null, "", "/?direct=0");
    const p = probe();
    expect(p.seen.at(-1)).toBe(false);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    p.unmount();
  });

  it("a throwing storage falls back to memory and never throws", () => {
    const boom = (): never => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    const p = probe();
    expect(p.seen.at(-1)).toBe(false);
    expect(() => p.set(true)).not.toThrow();
    expect(p.seen.at(-1)).toBe(true);
    p.unmount();
    // the in-memory copy is the only one, so it survives the last subscriber
    expect(getPhoneDirectPref()).toBe(true);
    setPhoneDirectPref(false);
    expect(getPhoneDirectPref()).toBe(false);
  });

  it("every subscriber is notified", () => {
    const a = probe();
    const b = probe();
    a.set(true);
    expect(b.seen.at(-1)).toBe(true);
    a.unmount();
    b.unmount();
  });

  it("a storage event from another tab flips the value", () => {
    const p = probe();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_DIRECT_KEY, newValue: "1" }));
    });
    expect(p.seen.at(-1)).toBe(true);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_DIRECT_KEY, newValue: null }));
    });
    expect(p.seen.at(-1)).toBe(false);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "other", newValue: "1" }));
    });
    expect(p.seen.at(-1)).toBe(false);
    p.unmount();
  });
});
