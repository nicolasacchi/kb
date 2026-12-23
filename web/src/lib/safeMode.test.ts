// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installMemStorage } from "./memStorage.testutil";
import {
  AUTO_SAFE_WINDOW_MS,
  CRASH_LOG_KEY,
  SAFE_KEY,
  __resetSafeModeMemory,
  crashWindow,
  isAutoSafeMode,
  isResettableKey,
  isSafeMode,
  parseSafeParam,
  recordRootCrash,
  resetLocalSettings,
  seedSafeModeFromUrl,
  setSafeMode,
} from "./safeMode";

beforeEach(() => {
  installMemStorage();
  __resetSafeModeMemory();
  window.history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.unstubAllGlobals();
  __resetSafeModeMemory();
});

describe("parseSafeParam", () => {
  it("only 1 and 0 mean something", () => {
    expect(parseSafeParam("1")).toBe(true);
    expect(parseSafeParam("0")).toBe(false);
    expect(parseSafeParam("yes")).toBeNull();
    expect(parseSafeParam(null)).toBeNull();
  });
});

describe("seedSafeModeFromUrl", () => {
  it("?safe=1 turns it on, persists it and strips the param", () => {
    window.history.replaceState(null, "", "/terminals?safe=1&x=2#h");
    seedSafeModeFromUrl();
    expect(isSafeMode()).toBe(true);
    expect(localStorage.getItem(SAFE_KEY)).toBe("1");
    expect(window.location.pathname + window.location.search + window.location.hash).toBe("/terminals?x=2#h");
  });

  it("?safe=0 turns it off and forgets the crash log", () => {
    setSafeMode(true);
    sessionStorage.setItem(CRASH_LOG_KEY, "[1]");
    window.history.replaceState(null, "", "/?safe=0");
    seedSafeModeFromUrl();
    expect(isSafeMode()).toBe(false);
    expect(sessionStorage.getItem(CRASH_LOG_KEY)).toBeNull();
  });

  it("no param leaves an existing flag alone", () => {
    setSafeMode(true);
    seedSafeModeFromUrl();
    expect(isSafeMode()).toBe(true);
  });
});

describe("automatic safe mode", () => {
  it("crashWindow keeps only recent timestamps and ignores garbage", () => {
    const now = 1_000_000;
    expect(crashWindow([now - AUTO_SAFE_WINDOW_MS - 1, now - 10, "x", null], now)).toEqual([now - 10, now]);
    expect(crashWindow("nope", now)).toEqual([now]);
  });

  it("one crash does not, two inside a minute do", () => {
    expect(recordRootCrash(1000)).toBe(false);
    expect(isSafeMode()).toBe(false);
    expect(recordRootCrash(1000 + 30_000)).toBe(true);
    expect(isSafeMode()).toBe(true);
    expect(isAutoSafeMode()).toBe(true);
  });

  it("two crashes more than a minute apart do not", () => {
    recordRootCrash(1000);
    expect(recordRootCrash(1000 + AUTO_SAFE_WINDOW_MS + 5)).toBe(false);
    expect(isSafeMode()).toBe(false);
  });

  it("a corrupt crash log does not throw", () => {
    sessionStorage.setItem(CRASH_LOG_KEY, "{not json");
    expect(() => recordRootCrash(5)).not.toThrow();
  });

  it("an operator-set flag is not auto", () => {
    setSafeMode(true);
    expect(isAutoSafeMode()).toBe(false);
  });
});

describe("resetLocalSettings", () => {
  it("removes kb settings but keeps event cursors and foreign keys", () => {
    localStorage.setItem("kb:prefs", "{}");
    localStorage.setItem("kb-term-labels", "[]");
    localStorage.setItem("kb.term.phoneDirect", "0");
    localStorage.setItem(SAFE_KEY, "1");
    localStorage.setItem("kb:lid:http://x", "5");
    localStorage.setItem("other", "keep");
    expect(resetLocalSettings()).toBe(4);
    expect(localStorage.getItem("kb:prefs")).toBeNull();
    expect(localStorage.getItem("kb:lid:http://x")).toBe("5");
    expect(localStorage.getItem("other")).toBe("keep");
    expect(isSafeMode()).toBe(false);
  });

  it("isResettableKey matches the same prefixes the static card uses", () => {
    expect(isResettableKey("kb:x")).toBe(true);
    expect(isResettableKey("kb.x")).toBe(true);
    expect(isResettableKey("kb-x")).toBe(true);
    expect(isResettableKey("kb:lid:y")).toBe(false);
    expect(isResettableKey("kbx")).toBe(false);
  });
});
