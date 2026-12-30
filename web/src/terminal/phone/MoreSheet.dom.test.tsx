// @vitest-environment jsdom
// PHUI-TERM - the More sheet: every verb that left the title rows and the dock head is reachable here, in order,
// each row runs the owner's own handler, and nothing takes focus from the proxy or the composer.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Icon } from "@kb/ui/icons";
import { Sheet } from "@kb/ui/Sheet";
import { barVerb } from "../moreVerbs";
import { WaysMenuContext } from "../ways/context";
import { MoreSheet, restoreFocusAfterMore, type MoreSheetProps } from "./MoreSheet";
import { createMoreActions, type MoreActionsStore } from "./moreActions";
import { phoneIconGuide } from "./iconGuide";
import { mount, press, type Mounted } from "./driveTestkit";
import { PHONE_SUGGEST_KEY, resetPhoneDirectPrefForTest, resetPhoneSuggestForTest, setPhoneDirectPref } from "./phoneDirectPref";

let m: Mounted | null = null;
let store: MoreActionsStore;

beforeEach(() => {
  store = createMoreActions();
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
  resetPhoneSuggestForTest();
});
afterEach(() => {
  m?.unmount();
  m = null;
  document.body.innerHTML = "";
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
  resetPhoneSuggestForTest();
});

const q = (id: string): HTMLElement | null => m!.host.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const must = (id: string): HTMLElement => {
  const el = q(id);
  if (!el) throw new Error(`missing ${id}`);
  return el;
};
const click = (id: string): void =>
  act(() => {
    must(id).click();
  });

function props(over: Partial<MoreSheetProps> = {}): MoreSheetProps {
  return {
    onClose: vi.fn(),
    store,
    grid: { cols: 120, rows: 40 },
    cropped: false,
    font: { size: 14, canDown: true, canUp: true, down: vi.fn(), up: vi.fn() },
    fullscreen: { available: true, on: false, toggle: vi.fn() },
    onRequestEnd: vi.fn(),
    ...over,
  };
}

function show(p: MoreSheetProps): MoreSheetProps {
  m = mount(<MoreSheet {...p} />);
  return p;
}

const register = (): { fit: ReturnType<typeof vi.fn>; release: ReturnType<typeof vi.fn>; commands: ReturnType<typeof vi.fn>; replies: ReturnType<typeof vi.fn> } => {
  const r = { fit: vi.fn(), release: vi.fn(), commands: vi.fn(), replies: vi.fn() };
  store.set("grid", { fit: r.fit, release: r.release, busy: false });
  store.set("commands", r.commands);
  store.set("replies", r.replies);
  return r;
};

describe("MoreSheet rows", () => {
  it("lists the verbs in order: Fit, Release, Text size, Read mode, Panels, Edit quick replies, Commands, host rows, Full screen, Icon guide, then End after a rule", () => {
    register();
    show(
      props({
        readMode: { on: false, toggle: vi.fn() },
        onPanels: vi.fn(),
        menuItems: [{ id: "x", label: "Host row", icon: "Info", onSelect: vi.fn() }],
      }),
    );
    const rows = [...m!.host.querySelectorAll<HTMLElement>(".kb-term-more__list > *")].map((e) => e.dataset.testid ?? e.tagName.toLowerCase());
    expect(rows).toEqual([
      "kb-term-more-fit",
      "kb-term-more-release",
      "div",
      "kb-term-more-read",
      "kb-term-more-panels",
      "kb-term-more-replies",
      "kb-term-more-commands",
      "kb-term-more-suggest",
      "kb-term-more-item-x",
      "kb-term-phone-fullscreen",
      "kb-term-more-guide",
      "hr",
      "kb-term-end",
    ]);
    expect(must("kb-term-end").className).toContain("kb-term-more__row--warn");
    expect(must("kb-term-end").textContent).toBe("End terminal");
  });

  it("the rows about the view stand above Commands; a switch among them stays open, an action closes the sheet", () => {
    register();
    const flip = vi.fn();
    const show1 = vi.fn();
    const p = show(
      props({
        viewItems: [
          { id: "one", label: "One", icon: "Terminal", onSelect: show1 },
          { id: "two", label: "Two", icon: "Comment", checked: true, onSelect: flip },
        ],
      }),
    );
    const ids = [...m!.host.querySelectorAll<HTMLElement>(".kb-term-more__list > *")].map((e) => e.dataset.testid);
    expect(ids.indexOf("kb-term-more-item-two")).toBe(ids.indexOf("kb-term-more-item-one") + 1);
    expect(ids.indexOf("kb-term-more-item-two")).toBeLessThan(ids.indexOf("kb-term-more-commands"));
    expect(must("kb-term-more-item-two").getAttribute("role")).toBe("switch");
    expect(must("kb-term-more-item-two").getAttribute("aria-checked")).toBe("true");
    click("kb-term-more-item-two");
    expect(flip).toHaveBeenCalledTimes(1);
    expect(p.onClose).not.toHaveBeenCalled();
    click("kb-term-more-item-one");
    expect(show1).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("with no terminal on show there is no text size, no keyboard suggestions and no guide to its icons", () => {
    show(props({ font: undefined }));
    for (const id of ["kb-term-phone-font-up", "kb-term-more-suggest", "kb-term-more-guide"]) expect(q(id), id).toBeNull();
    expect(q("kb-term-end")).not.toBeNull();
  });

  it("omits what has no owner: no dock means no Fit or Release, no key bar means no Commands, no shell means no Panels, no host means no End", () => {
    show(props({ onRequestEnd: undefined, fullscreen: { available: false, on: false, toggle: vi.fn() } }));
    for (const id of ["kb-term-more-fit", "kb-term-more-release", "kb-term-more-panels", "kb-term-more-replies", "kb-term-more-commands", "kb-term-end", "kb-term-phone-fullscreen"]) expect(q(id), id).toBeNull();
    expect(q("kb-term-more-guide")).not.toBeNull();
  });

  // KBDSUGG: the preference is a row of More now (a switch), shown only while direct typing is on and never on iOS.
  it("Suggestions is a switch row: On by default, flips the stored preference live, and the sheet stays open", () => {
    const p = show(props());
    const row = must("kb-term-more-suggest");
    expect(row.getAttribute("role")).toBe("switch");
    expect(row.getAttribute("aria-checked")).toBe("true");
    expect(row.textContent).toContain("Suggestions");
    click("kb-term-more-suggest");
    expect(window.localStorage.getItem(PHONE_SUGGEST_KEY)).toBe("off");
    expect(must("kb-term-more-suggest").getAttribute("aria-checked")).toBe("false");
    click("kb-term-more-suggest");
    expect(window.localStorage.getItem(PHONE_SUGGEST_KEY)).toBeNull();
    expect(must("kb-term-more-suggest").getAttribute("aria-checked")).toBe("true");
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("Suggestions is absent while direct typing is off, and on an iPhone", () => {
    setPhoneDirectPref(false);
    show(props());
    expect(q("kb-term-more-suggest")).toBeNull();
    m!.unmount();
    setPhoneDirectPref(true);
    const ua = Object.getOwnPropertyDescriptor(window.navigator, "userAgent");
    Object.defineProperty(window.navigator, "userAgent", { configurable: true, value: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15" });
    try {
      show(props());
      expect(q("kb-term-more-suggest")).toBeNull();
    } finally {
      if (ua) Object.defineProperty(window.navigator, "userAgent", ua);
      else delete (window.navigator as unknown as Record<string, unknown>).userAgent;
    }
  });

  it("Fit says the grid and whether it is cropped; Release shows only while the dock offers it", () => {
    store.set("grid", { fit: vi.fn(), release: null, busy: false });
    show(props({ cropped: true }));
    expect(must("kb-term-more-fit").querySelector(".kb-term-more__sub")!.textContent).toBe("120x40, cropped");
    expect(q("kb-term-more-release")).toBeNull();
    m!.unmount();
    store.set("grid", { fit: vi.fn(), release: vi.fn(), busy: false });
    show(props({ cropped: false }));
    expect(must("kb-term-more-fit").querySelector(".kb-term-more__sub")!.textContent).toBe("120x40, free");
    expect(q("kb-term-more-release")).not.toBeNull();
  });

  it("a Fit or Release tap closes the sheet first, then runs the dock's own handler once", () => {
    const r = register();
    const p = show(props());
    const order: string[] = [];
    (p.onClose as ReturnType<typeof vi.fn>).mockImplementation(() => order.push("close"));
    r.fit.mockImplementation(() => order.push("fit"));
    r.release.mockImplementation(() => order.push("release"));
    click("kb-term-more-fit");
    click("kb-term-more-release");
    expect(order).toEqual(["close", "fit", "close", "release"]);
  });

  it("Fit and Release are disabled while a take or release is in flight", () => {
    store.set("grid", { fit: vi.fn(), release: vi.fn(), busy: true });
    show(props());
    expect((must("kb-term-more-fit") as HTMLButtonElement).disabled).toBe(true);
    expect((must("kb-term-more-release") as HTMLButtonElement).disabled).toBe(true);
  });

  it("Fit, Full screen and Panels wear their desktop twins' icons, so no two of the rows look the same", () => {
    register();
    show(props({ onPanels: vi.fn() }));
    const drawn = (id: "fit" | "fullscreen" | "panels"): string => {
      const G = Icon[barVerb(id).icon];
      const one = mount(<G />);
      const svg = one.host.querySelector("svg")!.innerHTML;
      one.unmount();
      return svg;
    };
    const row = (id: string): string => must(id).querySelector("svg")!.innerHTML;
    expect(row("kb-term-more-fit")).toBe(drawn("fit"));
    expect(row("kb-term-phone-fullscreen")).toBe(drawn("fullscreen"));
    expect(row("kb-term-more-panels")).toBe(drawn("panels"));
    expect(must("kb-term-more-panels").textContent).toBe(barVerb("panels").label);
    expect(row("kb-term-more-fit")).not.toBe(row("kb-term-phone-fullscreen"));
  });

  it("the text size stepper keeps the sheet open, shows the size, and disables an end of the scale", () => {
    const p = props({ font: { size: 12, canDown: false, canUp: true, down: vi.fn(), up: vi.fn() } });
    show(p);
    expect(must("kb-term-phone-font-size").textContent).toBe("12 px");
    expect((must("kb-term-phone-font-down") as HTMLButtonElement).disabled).toBe(true);
    click("kb-term-phone-font-up");
    click("kb-term-phone-font-up");
    expect(p.font!.up).toHaveBeenCalledTimes(2);
    expect(p.onClose).not.toHaveBeenCalled();
    // The desktop's words: the name of the verb, and a tooltip that says the size too.
    expect(must("kb-term-phone-font-size").closest('[role="group"]')!.getAttribute("aria-label")).toBe("Text size");
    expect(must("kb-term-phone-font-down").getAttribute("aria-label")).toBe(barVerb("fontDown").label);
    expect(must("kb-term-phone-font-up").getAttribute("aria-label")).toBe(barVerb("fontUp").label);
    expect(must("kb-term-phone-font-up").getAttribute("title")).toBe("Larger text, now 12 px");
  });

  it("Edit quick replies, Commands, Full screen and a host row each close the sheet and run their one handler", () => {
    const r = register();
    const hostRow = vi.fn();
    const p = show(props({ menuItems: [{ id: "x", label: "Host row", icon: "Info", onSelect: hostRow }] }));
    click("kb-term-more-replies");
    click("kb-term-more-commands");
    click("kb-term-phone-fullscreen");
    click("kb-term-more-item-x");
    expect(r.replies).toHaveBeenCalledTimes(1);
    expect(r.commands).toHaveBeenCalledTimes(1);
    expect(p.fullscreen.toggle).toHaveBeenCalledTimes(1);
    expect(hostRow).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(4);
  });

  it("Panels leaves the closing to its owner: More's own close would hand the focus to the proxy and raise the keyboard", () => {
    const p = show(props({ onPanels: vi.fn() }));
    click("kb-term-more-panels");
    expect(p.onPanels).toHaveBeenCalledTimes(1);
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("Full screen names its state: Exit full screen while on, and no pressed state beside that name", () => {
    show(props({ fullscreen: { available: true, on: true, toggle: vi.fn() } }));
    const row = must("kb-term-phone-fullscreen");
    expect(row.textContent).toBe("Exit full screen");
    expect(row.hasAttribute("aria-pressed")).toBe(false);
  });

  it("End terminal asks the host (which owns the confirm) after closing, and nothing else", () => {
    const p = show(props());
    click("kb-term-end");
    expect(p.onRequestEnd).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("the Icon guide lists every icon-only control by name, and Back returns to the menu", () => {
    show(props());
    click("kb-term-more-guide");
    const guide = must("kb-term-icon-guide");
    const names = [...guide.querySelectorAll(".kb-term-more__guide-row .kb-term-more__label")].map((e) => e.textContent);
    const guided = phoneIconGuide("read", false);
    expect(names).toEqual(guided.map((g) => g.name));
    expect(names).toEqual(expect.arrayContaining(["Terminals", "Read mode", "More", "Hide panel", "Send", "Enter"]));
    expect(names).not.toContain("Conversation");
    expect(names).not.toContain("Panels");
    expect(guide.querySelectorAll(".kb-term-more__guide-row svg")).toHaveLength(guided.length);
    click("kb-term-icon-guide-back");
    expect(q("kb-term-icon-guide")).toBeNull();
    expect(q("kb-term-more-guide")).not.toBeNull();
  });

  it("where the bar's reading slot is the conversation, Read mode is a row here and the guide names the slot's icon", () => {
    const toggle = vi.fn();
    const p = show(props({ readMode: { on: false, toggle } }));
    click("kb-term-more-guide");
    const names = [...must("kb-term-icon-guide").querySelectorAll(".kb-term-more__guide-row .kb-term-more__label")].map((e) => e.textContent);
    expect(names).toContain("Conversation");
    expect(names).not.toContain("Read mode");
    click("kb-term-icon-guide-back");
    expect(must("kb-term-more-read").getAttribute("aria-pressed")).toBe("false");
    click("kb-term-more-read");
    expect(toggle).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("the guide lists Panels where the row is", () => {
    show(props({ onPanels: vi.fn() }));
    click("kb-term-more-guide");
    const names = [...must("kb-term-icon-guide").querySelectorAll(".kb-term-more__guide-row .kb-term-more__label")].map((e) => e.textContent);
    expect(names).toContain("Panels");
  });

  it("an owner that registers later (or unregisters) updates the rows live", () => {
    show(props());
    expect(q("kb-term-more-commands")).toBeNull();
    act(() => store.set("commands", vi.fn()));
    expect(q("kb-term-more-commands")).not.toBeNull();
    act(() => store.set("commands", undefined));
    expect(q("kb-term-more-commands")).toBeNull();
  });
});

describe("MoreSheet is not a shared Sheet: it never steals focus", () => {
  it("every row cancels pointerdown and mousedown, so a tap cannot move focus off the proxy", () => {
    register();
    show(props());
    for (const row of m!.host.querySelectorAll<HTMLElement>(".kb-term-more button")) {
      expect(press(row, "pointerdown").defaultPrevented, row.dataset.testid).toBe(true);
      expect(press(row, "mousedown").defaultPrevented, row.dataset.testid).toBe(true);
    }
  });

  it("with an editable element focused (the proxy, a composer) opening the sheet leaves it focused", () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    show(props());
    expect(document.activeElement).toBe(ta);
  });

  it("with nothing editable focused the panel itself takes focus (keyboard and screen-reader users land in it)", () => {
    show(props());
    expect(document.activeElement).toBe(must("kb-term-more-sheet"));
  });

  it("the panel is a modal dialog labelled More, with a polite live region for the cropped state", () => {
    show(props({ cropped: true }));
    const panel = must("kb-term-more-sheet");
    expect(panel.getAttribute("role")).toBe("dialog");
    expect(panel.getAttribute("aria-modal")).toBe("true");
    expect(panel.getAttribute("aria-label")).toBe("More");
    const live = must("kb-term-more-live");
    expect(live.getAttribute("aria-live")).toBe("polite");
    expect(live.textContent).toBe("Terminal is cropped");
  });

  it("PHUIPOL2: every row (and the font steppers) is in the tab order: none carries tabindex -1, each takes focus", () => {
    register();
    show(props({ menuItems: [{ id: "x", label: "Host row", icon: "Info", onSelect: vi.fn() }] }));
    const btns = [...m!.host.querySelectorAll<HTMLButtonElement>(".kb-term-more button")].filter((b) => !b.disabled);
    expect(btns.length).toBeGreaterThanOrEqual(8);
    for (const b of btns) {
      expect(b.getAttribute("tabindex"), b.dataset.testid).not.toBe("-1");
      act(() => b.focus());
      expect(document.activeElement, b.dataset.testid).toBe(b);
    }
  });

  it("PHUIPOL2: the icon guide's back row is in the tab order too", () => {
    show(props());
    click("kb-term-more-guide");
    const back = must("kb-term-icon-guide-back");
    expect(back.getAttribute("tabindex")).not.toBe("-1");
    act(() => back.focus());
    expect(document.activeElement).toBe(back);
  });

  it("Escape and the scrim close it", () => {
    const p = show(props());
    act(() => {
      must("kb-term-more-sheet").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(p.onClose).toHaveBeenCalledTimes(1);
    click("kb-term-more-scrim");
    expect(p.onClose).toHaveBeenCalledTimes(2);
  });
});

describe("MoreSheet keeps Tab inside", () => {
  /** Tab where the focus is; returns whether something took it from the browser. */
  const tab = (shiftKey = false): boolean => {
    const ev = new KeyboardEvent("keydown", { key: "Tab", shiftKey, bubbles: true, cancelable: true });
    act(() => {
      (document.activeElement ?? document.body).dispatchEvent(ev);
    });
    return ev.defaultPrevented;
  };

  /** As in the app: the terminal's own sheet around it, with its handle and a control that More covers. */
  function showInTerminalSheet(covered = <button data-testid="covered">Terminals</button>): void {
    register();
    const noop = (): void => {};
    m = mount(
      <Sheet open detent="full" onDetentChange={noop} onClose={noop} title="Terminal" initialFocus="none">
        {covered}
        <MoreSheet {...props()} />
      </Sheet>,
    );
  }

  it("goes round from the last row to the first and back, never to the terminal sheet's handle or a covered control", () => {
    showInTerminalSheet();
    act(() => must("kb-term-end").focus());
    expect(tab()).toBe(true);
    expect(document.activeElement).toBe(must("kb-term-more-fit"));
    expect(tab(true)).toBe(true);
    expect(document.activeElement).toBe(must("kb-term-end"));
    // Shift+Tab on the panel itself, where the focus stands when More opens.
    act(() => must("kb-term-more-sheet").focus());
    expect(tab(true)).toBe(true);
    expect(document.activeElement).toBe(must("kb-term-end"));
    // Between the ends the browser moves the focus.
    act(() => must("kb-term-more-commands").focus());
    expect(tab()).toBe(false);
  });

  it("goes into the panel from a composer that kept its caret", () => {
    showInTerminalSheet(<textarea data-testid="composer" />);
    act(() => must("composer").focus());
    tab();
    expect(document.activeElement).toBe(must("kb-term-more-fit"));
  });

  it("a Tab the proxy sends to the program stays the program's: the proxy keeps the focus", () => {
    const send = (e: { key: string; preventDefault(): void }): void => {
      if (e.key === "Tab") e.preventDefault();
    };
    showInTerminalSheet(<textarea data-testid="proxy" onKeyDown={send} />);
    act(() => must("proxy").focus());
    tab();
    expect(document.activeElement).toBe(must("proxy"));
  });

  it("the guide opens with the focus on its Back row, and Back returns it to the Icon guide row, never to another verb", () => {
    showInTerminalSheet();
    act(() => must("kb-term-more-guide").focus());
    click("kb-term-more-guide");
    expect(document.activeElement).toBe(must("kb-term-icon-guide-back"));
    click("kb-term-icon-guide-back");
    expect(document.activeElement).toBe(must("kb-term-more-guide"));
  });

  it("the guide leaves the focus on the proxy that holds the soft keyboard", () => {
    showInTerminalSheet(<textarea data-testid="proxy" />);
    act(() => must("proxy").focus());
    click("kb-term-more-guide");
    expect(document.activeElement).toBe(must("proxy"));
  });
});

describe("restoreFocusAfterMore", () => {
  it("hands focus back to the proxy while direct typing is on", () => {
    const proxy = document.createElement("textarea");
    proxy.setAttribute("data-kb-term-input", "");
    const btn = document.createElement("button");
    document.body.append(proxy, btn);
    btn.focus();
    restoreFocusAfterMore(btn);
    expect(document.activeElement).toBe(proxy);
  });

  it("opened with the keyboard on the More button, it closes back to that button, direct typing or not", () => {
    const proxy = document.createElement("textarea");
    proxy.setAttribute("data-kb-term-input", "");
    const btn = document.createElement("button");
    const panel = document.createElement("div");
    panel.className = "kb-term-more";
    panel.tabIndex = -1;
    document.body.append(proxy, btn, panel);
    panel.focus();
    restoreFocusAfterMore(btn, true);
    expect(document.activeElement).toBe(btn);
    proxy.remove();
    panel.focus();
    restoreFocusAfterMore(btn, true);
    expect(document.activeElement).toBe(btn);
  });

  it("returns focus to the More button when focus was inside the sheet (or nowhere), and leaves an outside owner alone", () => {
    const btn = document.createElement("button");
    const panel = document.createElement("div");
    panel.className = "kb-term-more";
    panel.tabIndex = -1;
    const other = document.createElement("textarea");
    document.body.append(btn, panel, other);
    panel.focus();
    restoreFocusAfterMore(btn);
    expect(document.activeElement).toBe(btn);
    other.focus();
    restoreFocusAfterMore(btn);
    expect(document.activeElement).toBe(other);
  });
});

describe("MoreSheet's last row and icons", () => {
  const drawn = (name: keyof typeof Icon): string => {
    const G = Icon[name];
    const one = mount(<G />);
    const svg = one.host.querySelector("svg")!.innerHTML;
    one.unmount();
    return svg;
  };
  const icon = (id: string): string => must(id).querySelector("svg")!.innerHTML;

  it("removes an ended terminal: Remove with the bin, still the host's request", () => {
    const p = show(props({ endRemove: true }));
    expect(must("kb-term-end").textContent).toBe("Remove");
    expect(icon("kb-term-end")).toBe(drawn("Trash"));
    click("kb-term-end");
    expect(p.onRequestEnd).toHaveBeenCalledTimes(1);
  });

  it("is off while the request is on its way", () => {
    const p = show(props({ endRemove: true, endPending: true }));
    expect((must("kb-term-end") as HTMLButtonElement).disabled).toBe(true);
    click("kb-term-end");
    expect(p.onRequestEnd).not.toHaveBeenCalled();
  });

  it("Expand output and Commands wear their own verbs' icons", () => {
    register();
    show(props({ expand: { state: { offered: true, enabled: true }, send: vi.fn(() => true) } }));
    expect(icon("kb-term-phone-expand")).toBe(drawn("Unfold"));
    expect(icon("kb-term-more-commands")).toBe(drawn("Commands"));
  });
});

describe("MoreSheet Expand output (TERMEXPAND)", () => {
  it("absent when the host offers none", () => {
    show(props());
    expect(q("kb-term-phone-expand")).toBeNull();
  });

  it("an enabled row sends through the host's send once and closes the sheet", () => {
    const send = vi.fn(() => true);
    const p = show(props({ expand: { state: { offered: true, enabled: true }, send } }));
    const row = must("kb-term-phone-expand") as HTMLButtonElement;
    expect(row.disabled).toBe(false);
    expect(row.textContent).toContain("Expand output");
    expect(row.className).toContain("kb-term-more__row");
    click("kb-term-phone-expand");
    expect(send).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("sits above Commands, so every row below Commands keeps its place from the bottom", () => {
    register();
    show(props({ expand: { state: { offered: true, enabled: true }, send: vi.fn(() => true) } }));
    const rows = [...m!.host.querySelectorAll<HTMLElement>(".kb-term-more__list > *")].map((e) => e.dataset.testid ?? "");
    expect(rows.indexOf("kb-term-phone-expand")).toBeGreaterThan(-1);
    expect(rows.indexOf("kb-term-phone-expand")).toBe(rows.indexOf("kb-term-more-commands") - 1);
  });

  it("a send that did not go out leaves the sheet open", () => {
    const send = vi.fn(() => false);
    const p = show(props({ expand: { state: { offered: true, enabled: true }, send } }));
    click("kb-term-phone-expand");
    expect(send).toHaveBeenCalledTimes(1);
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it.each(["Waiting on your answer", "Not attached", "Switch to Watch to use this"])("disabled with the reason %j, a tap does nothing", (reason) => {
    const send = vi.fn(() => true);
    const p = show(props({ expand: { state: { offered: true, enabled: false, reason }, send } }));
    const row = must("kb-term-phone-expand") as HTMLButtonElement;
    expect(row.disabled).toBe(true);
    expect(row.textContent).toContain(reason);
    // Real gestures, not only HTMLElement.click(): pointer and mouse events dispatched at the disabled row.
    act(() => {
      for (const t of ["pointerdown", "pointerup", "mousedown", "mouseup", "click"]) row.dispatchEvent(new MouseEvent(t, { bubbles: true }));
      row.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    click("kb-term-phone-expand");
    expect(send).not.toHaveBeenCalled();
    expect(p.onClose).not.toHaveBeenCalled();
  });
});

describe("MoreSheet rows of the agent's own keys", () => {
  const keys = [
    { id: "a", label: "Key A", icon: "Tools" as const, bytes: "\x1b[1" },
    { id: "b", label: "Key B", icon: "Pen" as const, bytes: "\x1b[2" },
  ];

  it("stand between Expand and Commands; a press sends that key and closes the sheet once it went out", () => {
    register();
    const send = vi.fn(() => false);
    const p = show(props({ expand: { state: { offered: true, enabled: true }, send: vi.fn(() => true) }, extraKeys: { keys, state: { enabled: true }, send } }));
    const rows = [...m!.host.querySelectorAll<HTMLElement>(".kb-term-more__list > *")].map((e) => e.dataset.testid ?? "");
    const at = rows.indexOf("kb-term-phone-expand");
    expect(rows.slice(at, at + 4)).toEqual(["kb-term-phone-expand", "kb-term-more-key-a", "kb-term-more-key-b", "kb-term-more-commands"]);
    click("kb-term-more-key-b");
    expect(send).toHaveBeenCalledWith(keys[1]);
    expect(p.onClose).not.toHaveBeenCalled();
    send.mockReturnValue(true);
    click("kb-term-more-key-a");
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("say why they are off, and do nothing then", () => {
    const send = vi.fn(() => true);
    show(props({ extraKeys: { keys, state: { enabled: false, reason: "Not attached" }, send } }));
    const row = must("kb-term-more-key-a") as HTMLButtonElement;
    expect(row.disabled).toBe(true);
    expect(row.textContent).toContain("Not attached");
    click("kb-term-more-key-a");
    expect(send).not.toHaveBeenCalled();
  });
});

describe("MoreSheet rows of the ways (WAYS-BUTTON)", () => {
  const under = (toEarlier: (() => void) | null, openList = vi.fn()) => {
    register();
    const p = props();
    m = mount(
      <WaysMenuContext.Provider value={{ openList, toEarlier }}>
        <MoreSheet {...p} />
      </WaysMenuContext.Provider>,
    );
    return { p, openList };
  };

  it("are above Commands, and Switch only while there is an earlier way", () => {
    const { p, openList } = under(null);
    const rows = [...m!.host.querySelectorAll<HTMLElement>(".kb-term-more__list > *")].map((e) => e.dataset.testid ?? "");
    expect(rows.indexOf("kb-term-more-from-earlier")).toBeGreaterThanOrEqual(0);
    expect(rows.indexOf("kb-term-more-from-earlier")).toBeLessThan(rows.indexOf("kb-term-more-commands"));
    expect(must("kb-term-more-from-earlier").textContent).toContain("From an earlier message...");
    expect(q("kb-term-more-to-earlier")).toBeNull();
    click("kb-term-more-from-earlier");
    expect(openList).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("Switch goes to the earlier way", () => {
    const to = vi.fn();
    under(to);
    expect(must("kb-term-more-to-earlier").textContent).toContain("Switch to the earlier way");
    click("kb-term-more-to-earlier");
    expect(to).toHaveBeenCalledTimes(1);
  });

  it("are not drawn for another tool", () => {
    show(props());
    expect(q("kb-term-more-from-earlier")).toBeNull();
    expect(q("kb-term-more-to-earlier")).toBeNull();
  });
});
