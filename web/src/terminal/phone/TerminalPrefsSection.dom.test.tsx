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
  it("the checkbox is ticked by default; unticking writes 0 and ticking clears it", () => {
    m = mount(<TerminalPrefsSection />);
    const box = byId(m.host, "settings-phone-direct") as HTMLInputElement;
    expect(box.checked).toBe(true);
    act(() => box.click());
    expect(box.checked).toBe(false);
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");
    expect(getPhoneDirectPref()).toBe(false);
    act(() => box.click());
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();
  });

  it("starts unticked when the opt-out is stored", () => {
    window.localStorage.setItem("kb.term.phoneDirect", "0");
    m = mount(<TerminalPrefsSection />);
    expect((byId(m.host, "settings-phone-direct") as HTMLInputElement).checked).toBe(false);
  });

  it("carries the honest caption (no Experimental) and mounts the notifications toggle", () => {
    m = mount(<TerminalPrefsSection />);
    const caption = byId(m.host, "settings-phone-direct-caption").textContent;
    expect(caption).toBe("On by default. Browser-local. If typing misbehaves on your keyboard, untick this to use the message composer instead.");
    expect(caption).not.toContain("Experimental");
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
