// @vitest-environment jsdom
// PHINPREF - the one-time "you can type straight into the terminal" hint.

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
  it("shows the first time, with the text and no focus steal", () => {
    m = mount(<DirectHint />);
    expect(hint()?.textContent).toContain("You can type straight into the terminal.");
    const ev = press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(ev.defaultPrevented).toBe(true);
    const mouse = press(maybeById(m.host, "kb-drive-direct-hint-try")!, "mousedown");
    expect(mouse.defaultPrevented).toBe(true);
  });

  it("pointerdown alone acts on nothing: a scroll that starts on a button leaves the pref off", () => {
    m = mount(<DirectHint />);
    press(maybeById(m.host, "kb-drive-direct-hint-try")!);
    press(maybeById(m.host, "kb-drive-direct-hint-try")!, "pointerup");
    expect(getPhoneDirectPref()).toBe(false);
    expect(hint()).not.toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBeNull();
    press(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(hint()).not.toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBeNull();
  });

  it("both buttons are reachable by keyboard (no negative tabindex)", () => {
    m = mount(<DirectHint />);
    for (const id of ["kb-drive-direct-hint-try", "kb-drive-direct-hint-dismiss"]) {
      const b = maybeById(m.host, id)!;
      expect(b.tagName).toBe("BUTTON");
      expect(b.getAttribute("type")).toBe("button");
      expect(b.hasAttribute("tabindex")).toBe(false);
      expect((b as HTMLButtonElement).tabIndex).toBeGreaterThanOrEqual(0);
    }
  });

  it("Dismiss marks it seen and a fresh mount no longer shows it", () => {
    m = mount(<DirectHint />);
    click(maybeById(m.host, "kb-drive-direct-hint-dismiss")!);
    expect(hint()).toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBe("1");
    expect(getPhoneDirectPref()).toBe(false);
    m.unmount();
    m = mount(<DirectHint />);
    expect(hint()).toBeNull();
  });

  it("Try it turns the pref on and marks it seen", () => {
    m = mount(<DirectHint />);
    click(maybeById(m.host, "kb-drive-direct-hint-try")!);
    expect(getPhoneDirectPref()).toBe(true);
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBe("1");
    expect(hint()).toBeNull();
  });

  it("never shows while the pref is on, and turning it on elsewhere counts as seen", () => {
    setPhoneDirectPref(true);
    m = mount(<DirectHint />);
    expect(hint()).toBeNull();
    expect(window.localStorage.getItem(DIRECT_HINT_KEY)).toBe("1");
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
