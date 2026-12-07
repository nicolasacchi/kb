// @vitest-environment jsdom
// PHINPREF - the reactive phone-direct pref store.

import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PHONE_DIRECT_KEY } from "./inputProxy";
import {
  PHONE_SUGGEST_KEY,
  getPhoneDirectPref,
  getPhoneSuggestOff,
  resetPhoneDirectPrefForTest,
  resetPhoneSuggestForTest,
  setPhoneDirectPref,
  setPhoneSuggestOff,
  usePhoneDirectPref,
  usePhoneSuggestOff,
} from "./phoneDirectPref";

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

describe("usePhoneDirectPref (default on, opt-out)", () => {
  it("round-trips: default on, set(false) stores 0, set(true) removes the key", () => {
    const p = probe();
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    p.set(false);
    expect(p.seen.at(-1)).toBe(false);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("0");
    p.set(true);
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    p.unmount();
  });

  it("a stored 0 reads as off on a fresh mount", () => {
    window.localStorage.setItem(PHONE_DIRECT_KEY, "0");
    const p = probe();
    expect(p.seen.at(-1)).toBe(false);
    p.unmount();
  });

  it("?direct=0 seeds off, persists 0 and is stripped from the URL", () => {
    window.history.replaceState({ k: 1 }, "", "/terminals/abcd?direct=0&x=2#h");
    const p = probe();
    expect(p.seen.at(-1)).toBe(false);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("0");
    expect(window.location.search).toBe("?x=2");
    expect(window.location.hash).toBe("#h");
    expect(window.history.state).toEqual({ k: 1 });
    p.unmount();
  });

  it("?direct=1 clears a remembered opt-out", () => {
    window.localStorage.setItem(PHONE_DIRECT_KEY, "0");
    window.history.replaceState(null, "", "/?direct=1");
    const p = probe();
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    expect(window.location.search).toBe("");
    p.unmount();
  });

  it("set(true) after ?direct=0 keeps it on across a re-seed (the param is gone)", () => {
    window.history.replaceState(null, "", "/?direct=0");
    const p = probe();
    p.set(true);
    p.unmount();
    expect(getPhoneDirectPref()).toBe(true);
    expect(window.location.search).toBe("");
  });

  it("a throwing storage is on, falls back to memory and never throws", () => {
    const boom = (): never => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    const p = probe();
    expect(p.seen.at(-1)).toBe(true);
    expect(() => p.set(false)).not.toThrow();
    expect(p.seen.at(-1)).toBe(false);
    p.unmount();
    // the in-memory copy is the only one, so it survives the last subscriber
    expect(getPhoneDirectPref()).toBe(false);
    setPhoneDirectPref(true);
    expect(getPhoneDirectPref()).toBe(true);
  });

  it("every subscriber is notified", () => {
    const a = probe();
    const b = probe();
    a.set(false);
    expect(b.seen.at(-1)).toBe(false);
    a.unmount();
    b.unmount();
  });

  it("a storage event from another tab flips the value", () => {
    const p = probe();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_DIRECT_KEY, newValue: "0" }));
    });
    expect(p.seen.at(-1)).toBe(false);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_DIRECT_KEY, newValue: null }));
    });
    expect(p.seen.at(-1)).toBe(true);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_DIRECT_KEY, newValue: "0" }));
    });
    expect(p.seen.at(-1)).toBe(false);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: null, newValue: null }));
    });
    expect(p.seen.at(-1)).toBe(true);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "other", newValue: "0" }));
    });
    expect(p.seen.at(-1)).toBe(true);
    p.unmount();
  });
});

describe("KBDSUGG: usePhoneSuggestOff (default On)", () => {
  beforeEach(() => resetPhoneSuggestForTest());

  function sprobe() {
    const seen: boolean[] = [];
    let set: (off: boolean) => void = () => undefined;
    function P() {
      const [off, s] = usePhoneSuggestOff();
      seen.push(off);
      set = s;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(P)));
    return { seen, set: (off: boolean) => act(() => set(off)), unmount: () => act(() => root.unmount()) };
  }

  it("defaults to On, persists off, clears on On", () => {
    expect(PHONE_SUGGEST_KEY).toBe("kb.term.phoneSuggest");
    const p = sprobe();
    expect(p.seen.at(-1)).toBe(false);
    p.set(true);
    expect(p.seen.at(-1)).toBe(true);
    expect(window.localStorage.getItem(PHONE_SUGGEST_KEY)).toBe("off");
    p.set(false);
    expect(window.localStorage.getItem(PHONE_SUGGEST_KEY)).toBeNull();
    p.unmount();
  });

  it("anything but a stored off reads as On", () => {
    window.localStorage.setItem(PHONE_SUGGEST_KEY, "1");
    expect(getPhoneSuggestOff()).toBe(false);
    resetPhoneSuggestForTest();
    window.localStorage.setItem(PHONE_SUGGEST_KEY, "off");
    expect(getPhoneSuggestOff()).toBe(true);
  });

  it("a throwing storage never throws and keeps the in-memory choice", () => {
    const boom = (): never => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    const p = sprobe();
    expect(p.seen.at(-1)).toBe(false);
    expect(() => p.set(true)).not.toThrow();
    expect(p.seen.at(-1)).toBe(true);
    p.unmount();
    expect(getPhoneSuggestOff()).toBe(true);
    expect(() => setPhoneSuggestOff(false)).not.toThrow();
  });

  it("a storage event from another tab syncs it", () => {
    const p = sprobe();
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_SUGGEST_KEY, newValue: "off" }));
    });
    expect(p.seen.at(-1)).toBe(true);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: PHONE_SUGGEST_KEY, newValue: null }));
    });
    expect(p.seen.at(-1)).toBe(false);
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "other", newValue: "off" }));
    });
    expect(p.seen.at(-1)).toBe(false);
    p.unmount();
  });
});
