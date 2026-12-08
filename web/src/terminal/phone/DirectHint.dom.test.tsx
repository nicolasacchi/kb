// @vitest-environment jsdom
// PHIN3 - the one-time "typing goes straight into the terminal" notice. PHUI-TERM: it is a 4 s toast above the
// key bar (never a row of the dock): no button, no focus, no tap.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DirectHint, DIRECT_HINT_KEY, DIRECT_HINT_MS } from "./DirectHint";
import { getPhoneDirectPref, resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { maybeById, mount, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});
afterEach(() => {
  m?.unmount();
  m = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});

const hint = () => maybeById(m!.host, "kb-drive-direct-hint");
const tick = (ms: number): void => {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
};

describe("DirectHint", () => {
  it("shows the first time while direct typing is on: a status toast with the text and nothing to tap or focus", () => {
    m = mount(<DirectHint />);
    const h = hint()!;
    expect(h.textContent).toBe("Typing goes straight into the terminal. Tap the keyboard key to switch it off.");
    expect(h.getAttribute("role")).toBe("status");
    expect(h.querySelector("button, a, input, [tabindex]")).toBeNull();
    expect(m.host.textContent).not.toContain("Got it");
    expect(maybeById(m.host, "kb-drive-direct-hint-dismiss")).toBeNull();
  });

  it("goes by itself after four seconds, not before, and a fresh mount does not show it again", () => {
    m = mount(<DirectHint />);
    expect(DIRECT_HINT_MS).toBe(4000);
    tick(DIRECT_HINT_MS - 1);
    expect(hint()).not.toBeNull();
    tick(1);
    expect(hint()).toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBe("1");
    expect(getPhoneDirectPref()).toBe(true);
    m.unmount();
    m = mount(<DirectHint />);
    expect(hint()).toBeNull();
  });

  it("the first key press or tap anywhere dismisses it at once", () => {
    m = mount(<DirectHint />);
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true }));
    });
    expect(hint()).toBeNull();
    m.unmount();
    window.localStorage.clear();
    m = mount(<DirectHint />);
    expect(hint()).not.toBeNull();
    act(() => {
      document.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
    expect(hint()).toBeNull();
  });

  it("never shows while the pref is off, and turning it off hides it", () => {
    setPhoneDirectPref(false);
    m = mount(<DirectHint />);
    expect(hint()).toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBeNull();
    act(() => setPhoneDirectPref(true));
    expect(hint()).not.toBeNull();
    act(() => setPhoneDirectPref(false));
    expect(hint()).toBeNull();
  });

  it("with a failing storage it shows once per mount and never loops", () => {
    const boom = (): never => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom, removeItem: boom });
    m = mount(<DirectHint />);
    expect(hint()).not.toBeNull();
    tick(DIRECT_HINT_MS);
    expect(hint()).toBeNull();
    tick(DIRECT_HINT_MS * 3);
    expect(hint()).toBeNull();
  });
});
