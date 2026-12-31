// @vitest-environment jsdom
// PHINPREF - Settings > Terminal.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TerminalPrefsSection from "./TerminalPrefsSection";
import { getPhoneDirectPref, getPhoneSuggestOff, resetPhoneDirectPrefForTest, resetPhoneSuggestForTest } from "./phoneDirectPref";
import { PALETTE_CHORDS, resetPaletteChordForTest } from "../commands/palette/paletteChord";
import { getContextLimit } from "../notify/contextFull";
import { getNotifySays } from "../notify/notifyPref";
import { resetOpenAsForTest } from "../openAs";
import { byId, maybeById, mount, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
beforeEach(() => {
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
  resetPaletteChordForTest();
  resetPhoneSuggestForTest();
});
afterEach(() => {
  vi.unstubAllGlobals();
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

describe("what a notification says", () => {
  it("is the terminal's name too unless less is chosen, and keeps the choice", () => {
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-notify-says") as HTMLSelectElement;
    expect(sel.value).toBe("name");
    act(() => {
      sel.value = "someone";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(getNotifySays()).toBe("someone");
    m.unmount();
    m = mount(<TerminalPrefsSection />);
    expect((byId(m.host, "settings-notify-says") as HTMLSelectElement).value).toBe("someone");
  });
});

describe("the context notice", () => {
  it("is on from 80% and keeps the choice", () => {
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-context-limit") as HTMLSelectElement;
    expect(sel.value).toBe("80");
    for (const v of ["off", "90"]) {
      act(() => {
        sel.value = v;
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      });
      expect(sel.value).toBe(v);
      expect(String(getContextLimit())).toBe(v);
    }
  });
});

describe("Open agents as", () => {
  it("offers Terminal, the default, and Conversation, and keeps the choice in this browser", () => {
    resetOpenAsForTest();
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-open-as") as HTMLSelectElement;
    expect([...sel.options].map((o) => o.textContent)).toEqual(["Terminal", "Conversation"]);
    expect(sel.value).toBe("terminal");
    act(() => {
      sel.value = "conversation";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(window.localStorage.getItem("kb.term.openAs")).toBe("conversation");
    expect(sel.value).toBe("conversation");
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

describe("KBDSUGG: the keyboard suggestions select", () => {
  const CAPTION =
    "Off hides the suggestion bar and stops autocorrect in the terminal, but you lose swipe typing and voice typing there. The message composer keeps both.";
  const choose = (sel: HTMLSelectElement, v: string) =>
    act(() => {
      sel.value = v;
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });

  it("defaults to On; Off writes kb.term.phoneSuggest=off and On clears it", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 7)" });
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-phone-suggest") as HTMLSelectElement;
    expect(sel.value).toBe("on");
    expect(sel.disabled).toBe(false);
    expect([...sel.options].map((o) => o.value)).toEqual(["on", "off"]);
    choose(sel, "off");
    expect(window.localStorage.getItem("kb.term.phoneSuggest")).toBe("off");
    expect(sel.value).toBe("off");
    expect(byId(m.host, "settings-phone-suggest-caption").textContent).toBe(CAPTION);
    choose(sel, "on");
    expect(window.localStorage.getItem("kb.term.phoneSuggest")).toBeNull();
  });

  it("on an iPhone the select is disabled, forced to On, and says why; nothing is stored", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)" });
    window.localStorage.setItem("kb.term.phoneSuggest", "off");
    m = mount(<TerminalPrefsSection />);
    const sel = byId(m.host, "settings-phone-suggest") as HTMLSelectElement;
    expect(sel.disabled).toBe(true);
    expect(sel.value).toBe("on");
    expect(byId(m.host, "settings-phone-suggest-caption").textContent).toBe(
      "Not available on iPhone: it would show the password AutoFill bar. The keyboard hints already sent are used.",
    );
    expect(getPhoneSuggestOff()).toBe(true);
  });

  it("on another platform the caption adds Android only", () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (X11; Linux x86_64)" });
    m = mount(<TerminalPrefsSection />);
    expect(byId(m.host, "settings-phone-suggest-caption").textContent).toBe(`${CAPTION} Android only.`);
  });
});
