// @vitest-environment jsdom
// PHIN3 - the one-time "typing goes straight into the terminal" notice.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DirectHint, DIRECT_HINT_KEY } from "./DirectHint";
import { getPhoneDirectPref, resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { maybeById, mount, press, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
beforeEach(() => {
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});
afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});

const click = (el: Element): void => {
  act(() => {
    (el as HTMLElement).click();
  });
};
const hint = () => maybeById(m!.host, "kb-drive-direct-hint");

describe("DirectHint", () => {
  it("shows the first time while direct typing is on, with the text and no focus steal", () => {
    m = mount(<DirectHint />);
    expect(hint()?.textContent).toContain("Typing goes straight into the terminal. Tap Use composer below to switch it off.");
    const ev = press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(ev.defaultPrevented).toBe(true);
    const mouse = press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!, "mousedown");
    expect(mouse.defaultPrevented).toBe(true);
    expect(maybeById(m.host, "kb-drive-direct-hint-try")).toBeNull();
    expect(m.host.textContent).not.toContain("Try it");
  });

  it("pointerdown alone acts on nothing: a scroll that starts on the button keeps the notice", () => {
    m = mount(<DirectHint />);
    press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!, "pointerup");
    expect(hint()).not.toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBeNull();
  });

  it("Got it is reachable by keyboard (no negative tabindex)", () => {
    m = mount(<DirectHint />);
    const b = maybeById(m.host, "kb-drive-direct-hint-dismiss")!;
    expect(b.tagName).toBe("BUTTON");
    expect(b.getAttribute("type")).toBe("button");
    expect(b.hasAttribute("tabindex")).toBe(false);
    expect(b.textContent).toBe("Got it");
  });

  it("Got it marks it seen, leaves the pref on and a fresh mount no longer shows it", () => {
    m = mount(<DirectHint />);
    click(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(hint()).toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBe("1");
    expect(getPhoneDirectPref()).toBe(true);
    m.unmount();
    m = mount(<DirectHint />);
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
    click(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(hint()).toBeNull();
  });
});
