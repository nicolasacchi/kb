// @vitest-environment jsdom
// PHINPREF - Settings > Terminal.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import TerminalPrefsSection from "./TerminalPrefsSection";
import { getPhoneDirectPref, resetPhoneDirectPrefForTest } from "./phoneDirectPref";
import { PALETTE_CHORDS, resetPaletteChordForTest } from "../commands/palette/paletteChord";
import { byId, maybeById, mount, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
beforeEach(() => {
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
  resetPaletteChordForTest();
});
afterEach(() => {
  m?.unmount();
  m = null;
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});

describe("TerminalPrefsSection", () => {
  it("the checkbox writes kb.term.phoneDirect and reflects it", () => {
    m = mount(<TerminalPrefsSection />);
    const box = byId(m.host, "settings-phone-direct") as HTMLInputElement;
    expect(box.checked).toBe(false);
    act(() => box.click());
    expect(box.checked).toBe(true);
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("1");
    expect(getPhoneDirectPref()).toBe(true);
    act(() => box.click());
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();
  });

  it("starts checked when the pref is already on", () => {
    window.localStorage.setItem("kb.term.phoneDirect", "1");
    m = mount(<TerminalPrefsSection />);
    expect((byId(m.host, "settings-phone-direct") as HTMLInputElement).checked).toBe(true);
  });

  it("carries the honest caption and mounts the notifications toggle", () => {
    m = mount(<TerminalPrefsSection />);
    expect(byId(m.host, "settings-phone-direct-caption").textContent).toBe(
      "Experimental until tested on your device. Browser-local. If it misbehaves, turn it off or use the composer.",
    );
    expect(maybeById(m.host, "settings-terminal-prefs")?.querySelectorAll('input[type="checkbox"]').length).toBe(2);
  });
});

describe("CMDKEYS: the palette chord select", () => {
  it("lists exactly the closed set and writes kb.term.paletteChord", () => {
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-palette-chord") as HTMLSelectElement;
    expect([...sel.options].map((o) => o.value)).toEqual([...PALETTE_CHORDS]);
    expect(sel.value).toBe("alt+k");
    act(() => {
      sel.value = "alt+j";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(window.localStorage.getItem("kb.term.paletteChord")).toBe("alt+j");
    expect(sel.value).toBe("alt+j");
    expect(byId(m.host, "settings-palette-chord-caption").textContent).toContain("choose Off");
  });
});
