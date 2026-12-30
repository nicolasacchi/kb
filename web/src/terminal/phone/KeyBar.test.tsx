// @vitest-environment jsdom
// T18 — the key bar: never takes focus, holds for Ctrl-C and the slash menu,
// sends key NAMES, and Esc on it never closes the Sheet.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Sheet } from "@kb/ui/Sheet";
import { toast } from "../../lib/toast";
import { terminalOwnsEscape } from "./escape";
import { CAPTION } from "./planSend";
import { LOST_BEFORE_TEXT } from "../inputLine";
import { KeyBar, moreToRight } from "./KeyBar";
import { LONG_PRESS_MS } from "@kb/ui/useLongPressLabel";
import { byId, click, maybeById, mkDrive, mount, press, rigFetch, settle, tap as fingerTap, type FetchRig, type Mounted } from "./driveTestkit";
import type { Drive } from "./driveApi";
import { DirectInputContext, type DirectInput } from "./directInput";
import { createDirectLine } from "./directLine";
import { createStickyMods } from "./stickyMods";
import { resetPhoneDirectPrefForTest } from "./phoneDirectPref";
import { MoreActionsContext, createMoreActions, type MoreActionsStore } from "./moreActions";
import { lineFact } from "./lineFact";
import { renderToStaticMarkup } from "react-dom/server";
import type { ConfirmOptions } from "../../components/ConfirmProvider";
import { wrap } from "../commands/palette/paletteTestkit";

// CMDSHEET: the sheet's list reads the identity gate; not admitted = the shipped catalogue, no fetch.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: false }),
}));

let m: Mounted | null = null;
let rig: FetchRig;
// PHUI-TERM: there is no Cmds key. The More sheet's Commands row runs the action the bar registers here.
let more: MoreActionsStore;

beforeEach(() => {
  localStorage.clear();
  lineFact.clear("abcd1234");
  rig = rigFetch();
  more = createMoreActions();
});

const withMore = (ui: React.ReactElement): React.ReactElement => <MoreActionsContext.Provider value={more}>{ui}</MoreActionsContext.Provider>;
/** Press the More sheet's "Commands" row. */
const openCommands = (): void => {
  const run = more.get().commands;
  if (!run) throw new Error("no commands action registered");
  act(() => run());
};

afterEach(() => {
  m?.unmount();
  m = null;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function bar(drive: Drive, onCaption = vi.fn(), onTyped = vi.fn()) {
  m = mount(<KeyBar drive={drive} onCaption={onCaption} onTyped={onTyped} />);
  return { onCaption, onTyped };
}

function sheetBar(drive: Drive) {
  m = mount(wrap(withMore(<KeyBar drive={drive} onCaption={vi.fn()} onTyped={vi.fn()} />)));
}

const keyBody = (i: number): unknown => rig.calls[i].json?.keys;

describe("KeyBar", () => {
  it("(a) a press is prevented on pointerdown AND mousedown, the buttons are tabIndex -1, and focus stays on the textarea", async () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    bar(mkDrive());
    const buttons = [...m!.host.querySelectorAll("button")];
    expect(buttons.length).toBeGreaterThanOrEqual(11);
    for (const b of buttons) {
      expect(b.tabIndex, b.dataset.testid).toBe(-1);
      expect(press(b, "mousedown").defaultPrevented, `${b.dataset.testid} mousedown`).toBe(true);
    }
    const tab = byId(m!.host, "kb-drive-key-Tab");
    expect(press(tab, "pointerdown").defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(ta);
    await settle();
    ta.remove();
  });

  it("sends the first plain key as its NAME at once on its tap, and the taps made meanwhile in one request, in order", async () => {
    const { onTyped } = bar(mkDrive());
    fingerTap(byId(m!.host, "kb-drive-key-Tab"));
    // Before anything was awaited: a single tap waits for nothing.
    expect(rig.calls).toHaveLength(1);
    for (const name of ["S-Tab", "Up", "Down", "Left", "Right", "C-u", "Esc"]) {
      fingerTap(byId(m!.host, `kb-drive-key-${name}`));
    }
    await vi.waitFor(() => expect(onTyped).toHaveBeenCalledTimes(8));
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys", "/api/terms/abcd1234/keys"]);
    expect(keyBody(0)).toEqual(["Tab"]);
    expect(keyBody(1)).toEqual(["S-Tab", "Up", "Down", "Left", "Right", "C-u", "Esc"]);
    for (const c of rig.calls) expect(c.json?.viewer).toBe("ws-abc1234567");
  });

  it("taps behind a lost key are not sent, and one message says so", async () => {
    const err = vi.spyOn(toast, "err");
    rig.reply(503, { detail: "terminal runner unavailable" });
    const { onTyped } = bar(mkDrive());
    for (const name of ["Up", "Down", "Tab"]) fingerTap(byId(m!.host, `kb-drive-key-${name}`));
    fingerTap(byId(m!.host, "kb-drive-key-Enter"));
    await vi.waitFor(() => expect(err).toHaveBeenCalledTimes(2));
    await settle();
    expect(new Set(err.mock.calls.map((c) => c[0]))).toEqual(new Set(["terminal runner unavailable", LOST_BEFORE_TEXT]));
    expect(rig.calls).toHaveLength(1);
    expect(onTyped).not.toHaveBeenCalled();
    // The next tap starts afresh.
    fingerTap(byId(m!.host, "kb-drive-key-Up"));
    await settle();
    expect(rig.calls).toHaveLength(2);
  });

  it("FUKEYBAR: Backspace sends the name BSpace on a tap and never takes focus", async () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    bar(mkDrive());
    const b = byId(m!.host, "kb-drive-key-BSpace");
    expect(b.tabIndex).toBe(-1);
    expect(press(b, "mousedown").defaultPrevented).toBe(true);
    fingerTap(b);
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
    expect(keyBody(0)).toEqual(["BSpace"]);
    expect(document.activeElement).toBe(ta);
    ta.remove();
  });

  it("FUKEYBAR: Ctrl-D is a hold (a tap says so and sends nothing; 600 ms sends one C-d)", async () => {
    vi.useFakeTimers();
    const { onCaption } = bar(mkDrive());
    const d = (): HTMLElement => byId(m!.host, "kb-drive-key-C-d");
    press(d(), "pointerdown");
    press(d(), "pointerup");
    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    expect(rig.calls).toHaveLength(0);
    expect(onCaption).toHaveBeenLastCalledWith(CAPTION.holdCtrlD);
    press(d(), "pointerdown");
    await act(async () => {
      vi.advanceTimersByTime(600);
    });
    await settle();
    press(d(), "pointerup");
    expect(rig.calls).toHaveLength(1);
    expect(keyBody(0)).toEqual(["C-d"]);
  });

  it("the Enter button is the enter op (not a key), and a 409 shows its reason as the caption", async () => {
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "output never went quiet" });
    const { onCaption } = bar(mkDrive());
    fingerTap(byId(m!.host, "kb-drive-key-Enter"));
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/enter"]);
    expect(onCaption).toHaveBeenLastCalledWith(CAPTION.enterRefused("output never went quiet"));
  });

  it("a REST Enter and a REST Tab both report that something was typed", async () => {
    const { onTyped } = bar(mkDrive());
    fingerTap(byId(m!.host, "kb-drive-key-Enter"));
    await settle();
    expect(onTyped).toHaveBeenCalledTimes(1);
    fingerTap(byId(m!.host, "kb-drive-key-Tab"));
    await settle();
    expect(onTyped).toHaveBeenCalledTimes(2);
  });

  it("a failed key is a toast, never a silent catch", async () => {
    const err = vi.spyOn(toast, "err");
    rig.reply(503, { type: "urn:kb:errors:terminal-runner-unavailable", detail: "terminal runner unavailable" });
    bar(mkDrive());
    fingerTap(byId(m!.host, "kb-drive-key-Tab"));
    await settle();
    expect(err).toHaveBeenCalledWith("terminal runner unavailable");
  });

  describe("(b) Ctrl-C is a hold", () => {
    const ctrlC = (): HTMLElement => byId(m!.host, "kb-drive-key-C-c");

    it("a quick tap sends nothing and says to hold", async () => {
      vi.useFakeTimers();
      const { onCaption } = bar(mkDrive());
      press(ctrlC(), "pointerdown");
      press(ctrlC(), "pointerup");
      await act(async () => {
        vi.advanceTimersByTime(2000);
      });
      expect(rig.calls).toHaveLength(0);
      expect(onCaption).toHaveBeenLastCalledWith("Hold to send Ctrl-C");
    });

    it("releasing just before 600 ms sends nothing", async () => {
      vi.useFakeTimers();
      bar(mkDrive());
      press(ctrlC(), "pointerdown");
      await act(async () => {
        vi.advanceTimersByTime(599);
      });
      press(ctrlC(), "pointerup");
      await act(async () => {
        vi.advanceTimersByTime(2000);
      });
      expect(rig.calls).toHaveLength(0);
    });

    it("holding 600 ms sends exactly one C-c, and the release adds nothing", async () => {
      vi.useFakeTimers();
      const { onTyped } = bar(mkDrive());
      press(ctrlC(), "pointerdown");
      await act(async () => {
        vi.advanceTimersByTime(600);
      });
      await settle();
      expect(rig.calls).toHaveLength(1);
      expect(keyBody(0)).toEqual(["C-c"]);
      press(ctrlC(), "pointerup");
      await act(async () => {
        vi.advanceTimersByTime(5000);
      });
      await settle();
      expect(rig.calls).toHaveLength(1);
      expect(onTyped).toHaveBeenCalledTimes(1);
    });

    it("dragging off the button, or a system cancel, ends the hold without sending", async () => {
      vi.useFakeTimers();
      bar(mkDrive());
      for (const type of ["pointerout", "pointercancel"]) {
        press(ctrlC(), "pointerdown");
        act(() => {
          // React derives `onPointerLeave` from `pointerout` (target left, no related target).
          ctrlC().dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 1, relatedTarget: null }));
        });
        await act(async () => {
          vi.advanceTimersByTime(2000);
        });
      }
      expect(rig.calls).toHaveLength(0);
    });
  });

  describe("(c) the command sheet", () => {
    const slash = (): HTMLElement => byId(m!.host, "kb-drive-key-Slash");
    const sheet = (): HTMLElement | null => maybeById(m!.host, "kb-drive-cmdsheet");

    it("there is no Cmds key: the sheet opens from the More row (the registered action) and never takes focus", () => {
      const ta = document.createElement("textarea");
      document.body.appendChild(ta);
      ta.focus();
      sheetBar(mkDrive({ harness: "omp" }));
      expect(maybeById(m!.host, "kb-drive-key-cmds")).toBeNull();
      expect(sheet()).toBeNull();
      openCommands();
      expect(sheet()).not.toBeNull();
      expect(document.activeElement).toBe(ta);
      ta.remove();
    });

    it("the open sheet is a sibling of the toolbar, never inside it", () => {
      sheetBar(mkDrive());
      openCommands();
      const dialog = sheet()!;
      expect(dialog.getAttribute("role")).toBe("dialog");
      expect(dialog.closest('[role="toolbar"]')).toBeNull();
      const bar = byId(m!.host, "kb-drive-keybar");
      expect(bar.getAttribute("role")).toBe("toolbar");
      expect(bar.contains(dialog)).toBe(false);
      expect(dialog.parentElement).toBe(bar.parentElement);
      expect(dialog.parentElement!.classList.contains("kb-drive__keybar-wrap")).toBe(true);
    });

    it("the sheet lists the bound harness's catalogue and a tapped row pastes it, never entering", async () => {
      const ta = document.createElement("textarea");
      document.body.appendChild(ta);
      ta.focus();
      sheetBar(mkDrive({ harness: "omp" }));
      openCommands();
      const rows = [...sheet()!.querySelectorAll('[data-testid="kb-cmdp-row"]')];
      expect(rows.map((r) => r.querySelector(".kb-cmdp__label")?.textContent)).toContain("/shake");
      expect(sheet()!.textContent).not.toContain("/help");
      const shake = rows.find((r) => r.querySelector(".kb-cmdp__label")?.textContent === "/shake") as HTMLElement;
      expect(press(shake, "mousedown").defaultPrevented).toBe(true);
      click(shake);
      await settle();
      expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
      expect(rig.calls[0].json).toEqual({ text: "/shake", viewer: "ws-abc1234567" });
      expect(sheet()).toBeNull();
      expect(document.activeElement).toBe(ta);
      ta.remove();
    });

    it("the Close button closes the sheet without taking focus", () => {
      const ta = document.createElement("textarea");
      document.body.appendChild(ta);
      ta.focus();
      sheetBar(mkDrive());
      openCommands();
      const close = byId(m!.host, "kb-drive-cmdsheet-close");
      expect(press(close, "mousedown").defaultPrevented).toBe(true);
      expect(press(close).defaultPrevented).toBe(true);
      expect(sheet()).toBeNull();
      expect(document.activeElement).toBe(ta);
      ta.remove();
    });

    it("a held / opens the same sheet and the hold's release sends no key", async () => {
      vi.useFakeTimers();
      sheetBar(mkDrive({ harness: "omp" }));
      expect(sheet()).toBeNull();
      press(slash(), "pointerdown");
      await act(async () => {
        vi.advanceTimersByTime(449);
      });
      expect(sheet()).toBeNull();
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      press(slash(), "pointerup");
      expect(sheet()).not.toBeNull();
      expect(rig.calls).toHaveLength(0);
    });

    it("a tap on / sends the literal Slash key and opens no sheet", async () => {
      vi.useFakeTimers();
      sheetBar(mkDrive({ harness: "omp" }));
      press(slash(), "pointerdown");
      press(slash(), "pointerup");
      await settle();
      expect(sheet()).toBeNull();
      expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
      expect(keyBody(0)).toEqual(["Slash"]);
    });

    it("the old hard-coded slash menu is gone", () => {
      sheetBar(mkDrive({ harness: "omp" }));
      openCommands();
      expect(maybeById(m!.host, "kb-drive-slashmenu")).toBeNull();
    });
  });

  describe("(e) the Claude guard on Left", () => {
    it("asks first, and sends only once confirmed", async () => {
      const confirm = vi.fn(async () => {
        expect(rig.calls, "confirm runs before the request").toHaveLength(0);
        return true;
      });
      bar(mkDrive({ harness: "claude", confirm }));
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).toHaveBeenCalledTimes(1);
      expect(keyBody(0)).toEqual(["Left"]);
    });

    it("declining sends nothing", async () => {
      const confirm = vi.fn(async () => false);
      bar(mkDrive({ harness: "claude", confirm }));
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(rig.calls).toHaveLength(0);
    });

    it("TERMLEFT: Left on a fresh terminal asks with the do-not-ask box; ticked+confirmed suppresses", async () => {
      // The box's own onChange wiring is driven in the Playwright test (`check()`); here the shared state
      // object the body carries is ticked, which is exactly what the checkbox does.
      const confirm = vi.fn(async (o: ConfirmOptions) => {
        expect(renderToStaticMarkup(<>{o.body}</>)).toContain("Do not ask again for this terminal");
        const el = o.body as React.ReactElement<{ box: { checked: boolean } }>;
        expect(el.props.box.checked).toBe(false);
        el.props.box.checked = true;
        return true;
      });
      const d = mkDrive({ harness: "claude", confirm });
      bar(d);
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).toHaveBeenCalledTimes(1);
      expect(localStorage.getItem(`kb.term.leftok.${d.termId}`)).toBe("1");
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).toHaveBeenCalledTimes(1);
      expect(rig.calls).toHaveLength(2);
    });

    it("TERMLEFT: ticked then cancelled records nothing; the body renders the box", async () => {
      const confirm = vi.fn(async (o: ConfirmOptions) => {
        expect(renderToStaticMarkup(<>{o.body}</>)).toContain("kb-drive-left-noask");
        (o.body as React.ReactElement<{ box: { checked: boolean } }>).props.box.checked = true;
        return false;
      });
      const d = mkDrive({ harness: "claude", confirm });
      bar(d);
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(localStorage.getItem(`kb.term.leftok.${d.termId}`)).toBeNull();
      expect(rig.calls).toHaveLength(0);
    });

    it("TERMLEFT: Left after text sent goes at once; Enter makes it ask again", async () => {
      const confirm = vi.fn(async () => true);
      const d = mkDrive({ harness: "claude", confirm });
      lineFact.set(d.termId, true);
      bar(d);
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).not.toHaveBeenCalled();
      expect(keyBody(0)).toEqual(["Left"]);
      fingerTap(byId(m!.host, "kb-drive-key-Enter"));
      await settle();
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).toHaveBeenCalledTimes(1);
    });

    it("asks on every Left (the SPA cannot see the prompt)", async () => {
      const confirm = vi.fn(async () => true);
      bar(mkDrive({ harness: "claude", confirm }));
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      fingerTap(byId(m!.host, "kb-drive-key-Left"));
      await settle();
      expect(confirm).toHaveBeenCalledTimes(2);
    });
  });

  it("(d) Esc sends the Escape key and does not close the Sheet, even with focus in the composer", async () => {
    const onClose = vi.fn();
    m = mount(
      <Sheet
        open
        detent="full"
        onDetentChange={() => {}}
        onClose={onClose}
        title="Terminal"
        ignoreEscape={terminalOwnsEscape}
      >
        <div data-kb-term-root="">
          <KeyBar drive={mkDrive()} onCaption={() => {}} />
          <textarea data-testid="ta" />
        </div>
      </Sheet>,
    );
    fingerTap(byId(document.body, "kb-drive-key-Esc"));
    await settle();
    expect(keyBody(0)).toEqual(["Esc"]);
    expect(onClose).not.toHaveBeenCalled();

    // An Escape KEYBOARD event from the composer is the terminal's, not the Sheet's.
    const ta = byId(document.body, "ta");
    ta.focus();
    act(() => {
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).not.toHaveBeenCalled();

    // Control: the same keystroke on the sheet itself, outside the terminal root, still closes it.
    const panel = document.querySelector("[data-kb-sheet]") as HTMLElement;
    act(() => {
      panel.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("PHONEKEYS: a swipe on the key row sends nothing", () => {
  const key = (name: string): HTMLElement => byId(m!.host, `kb-drive-key-${name}`);

  it("contact alone and a press the scroll takes over send nothing; a tap sends one key", async () => {
    bar(mkDrive());
    for (const name of ["Esc", "BSpace", "Enter"]) {
      press(key(name), "pointerdown");
      press(key(name), "pointercancel");
    }
    press(key("Tab"), "pointerdown");
    press(byId(m!.host, "kb-drive-direct-toggle"), "pointerdown");
    press(byId(m!.host, "kb-drive-direct-toggle"), "pointercancel");
    await settle();
    expect(rig.calls).toHaveLength(0);
    expect(localStorage.getItem("kb.term.phoneDirect")).toBeNull();
    fingerTap(key("Esc"));
    await settle();
    expect(rig.calls).toHaveLength(1);
    expect(keyBody(0)).toEqual(["Esc"]);
  });

  it("an icon key held long enough to show its name sends nothing on release; the next tap sends", async () => {
    vi.useFakeTimers();
    bar(mkDrive());
    press(key("BSpace"), "pointerdown");
    await act(async () => {
      vi.advanceTimersByTime(LONG_PRESS_MS);
    });
    press(key("BSpace"), "pointerup");
    click(key("BSpace"));
    await settle();
    expect(rig.calls).toHaveLength(0);
    fingerTap(key("BSpace"));
    await settle();
    expect(rig.calls).toHaveLength(1);
  });

  it("a scroll keeps the name from showing (new output in the terminal): the slow press then sends", async () => {
    vi.useFakeTimers();
    bar(mkDrive());
    press(key("BSpace"), "pointerdown");
    const output = document.body.appendChild(document.createElement("div"));
    act(() => void output.dispatchEvent(new Event("scroll")));
    await act(async () => {
      vi.advanceTimersByTime(LONG_PRESS_MS);
    });
    expect(document.querySelector(".kb-longlabel")).toBeNull();
    press(key("BSpace"), "pointerup");
    click(key("BSpace"));
    await settle();
    expect(rig.calls).toHaveLength(1);
    output.remove();
  });

  it("a long press the browser sends no click for does not swallow a later click", async () => {
    vi.useFakeTimers();
    bar(mkDrive());
    press(key("BSpace"), "pointerdown");
    await act(async () => {
      vi.advanceTimersByTime(LONG_PRESS_MS);
    });
    press(key("BSpace"), "pointerup");
    await act(async () => {
      vi.advanceTimersByTime(5000);
    });
    click(key("BSpace"));
    await settle();
    expect(rig.calls).toHaveLength(1);
  });

  it("a key with a written name has no name to show: a slow press still sends", async () => {
    vi.useFakeTimers();
    bar(mkDrive());
    press(key("Esc"), "pointerdown");
    await act(async () => {
      vi.advanceTimersByTime(LONG_PRESS_MS);
    });
    press(key("Esc"), "pointerup");
    click(key("Esc"));
    await settle();
    expect(rig.calls).toHaveLength(1);
  });

  it("a click with no press before it (assistive tech) sends", async () => {
    bar(mkDrive());
    click(key("Esc"));
    await settle();
    expect(rig.calls).toHaveLength(1);
  });
});

describe("FUTERMPOLISH W6d: the key row that scrolls says so", () => {
  it("moreToRight: true only while keys sit past the right edge", () => {
    expect(moreToRight({ scrollLeft: 0, clientWidth: 360, scrollWidth: 600 })).toBe(true);
    expect(moreToRight({ scrollLeft: 100, clientWidth: 360, scrollWidth: 600 })).toBe(true);
    expect(moreToRight({ scrollLeft: 240, clientWidth: 360, scrollWidth: 600 })).toBe(false);
    expect(moreToRight({ scrollLeft: 0, clientWidth: 600, scrollWidth: 600 })).toBe(false);
    // not laid out yet (jsdom, a hidden tree): no fade
    expect(moreToRight({ scrollLeft: 0, clientWidth: 0, scrollWidth: 600 })).toBe(false);
  });

  it("the row carries data-more=right while it overflows, and loses it at the end of the scroll", () => {
    const sw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
    const cw = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    Object.defineProperty(HTMLElement.prototype, "scrollWidth", { configurable: true, get: () => 600 });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 360 });
    try {
      bar(mkDrive());
      const keys = byId(m!.host, "kb-drive-keys");
      expect(keys.getAttribute("data-more")).toBe("right");
      keys.scrollLeft = 240;
      act(() => {
        keys.dispatchEvent(new Event("scroll"));
      });
      expect(keys.getAttribute("data-more")).toBeNull();
    } finally {
      if (sw) Object.defineProperty(HTMLElement.prototype, "scrollWidth", sw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
      if (cw) Object.defineProperty(HTMLElement.prototype, "clientWidth", cw);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
    }
  });
});

// PHIN2 - the key bar over the proxy's WS path, with the sticky Ctrl.
describe("KeyBar over the direct-typing WS path (PHIN2)", () => {
  function directBar(over: Partial<DirectInput> = {}, drive: Drive = mkDrive()) {
    let clock = 0;
    const send = vi.fn((_d: string) => true);
    const line = createDirectLine();
    line.configure(drive.harness, drive.confirm);
    const direct: DirectInput = {
      send,
      mods: createStickyMods(() => clock),
      appCursor: () => false,
      harness: drive.harness,
      confirm: drive.confirm,
      line,
      ...over,
    };
    const onTyped = vi.fn();
    m = mount(
      wrap(
        withMore(
          <DirectInputContext.Provider value={direct}>
            <KeyBar drive={drive} onCaption={vi.fn()} onTyped={onTyped} />
          </DirectInputContext.Provider>,
        ),
      ),
    );
    return { direct, send, onTyped, tick: (ms: number) => (clock += ms) };
  }
  const ctrl = (): HTMLElement => byId(m!.host, "kb-drive-key-ctrl");
  const tap = (name: string) => fingerTap(byId(m!.host, `kb-drive-key-${name}`));

  it("a key is its raw bytes on the WS, with no REST call", async () => {
    const { send, onTyped } = directBar();
    for (const name of ["Esc", "Tab", "S-Tab", "Up", "BSpace", "C-u"]) tap(name);
    // `/` is a hold key: a tap is pointerdown then pointerup.
    press(byId(m!.host, "kb-drive-key-Slash"), "pointerdown");
    press(byId(m!.host, "kb-drive-key-Slash"), "pointerup");
    await settle();
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b", "\t", "\x1b[Z", "\x1b[A", "\x7f", "\x15", "/"]);
    expect(rig.calls).toHaveLength(0);
    expect(onTyped).toHaveBeenCalledTimes(7);
  });

  it("the arrows follow application cursor-keys mode", () => {
    const { send } = directBar({ appCursor: () => true });
    tap("Up");
    tap("Left");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1bOA", "\x1bOD"]);
  });

  it("without the context the bar is the REST bar (no Ctrl button)", async () => {
    bar(mkDrive());
    expect(maybeById(m!.host, "kb-drive-key-ctrl")).toBeNull();
    tap("Esc");
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
  });

  it("Ctrl follows Ctrl-U in the scrolling keys (so Esc, Ctrl-C and the arrows lead) and aria-pressed goes false, true (armed), true (locked), false", () => {
    const { tick } = directBar();
    expect(byId(m!.host, "kb-drive-key-C-u").nextElementSibling).toBe(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
    expect(ctrl().textContent).toBe("Ctrl");
    fingerTap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    expect(ctrl().dataset.mod).toBe("armed");
    tick(100);
    fingerTap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    expect(ctrl().dataset.mod).toBe("locked");
    expect(ctrl().textContent).toBe("Ctrl lock");
    fingerTap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("an armed Ctrl takes the next bar key once: Esc and y go plain, Up becomes Ctrl+Up", () => {
    const { send } = directBar();
    fingerTap(ctrl());
    tap("Esc");
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
    fingerTap(ctrl());
    tap("Up");
    fingerTap(ctrl());
    tap("Right");
    tap("Right");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b", "\x1b[1;5A", "\x1b[1;5C", "\x1b[C"]);
  });

  it("a key Ctrl does not change consumes the latch and goes plain", () => {
    const { send } = directBar();
    fingerTap(ctrl());
    tap("Tab");
    tap("Tab");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\t", "\t"]);
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("a locked Ctrl keeps applying until tapped off", () => {
    const { send, tick } = directBar();
    fingerTap(ctrl());
    tick(100);
    fingerTap(ctrl());
    tap("Up");
    tap("Down");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b[1;5A", "\x1b[1;5B"]);
    expect(ctrl().dataset.mod).toBe("locked");
  });

  it("a refused WS send toasts and sends no REST fallback", async () => {
    const err = vi.spyOn(toast, "err");
    directBar({ send: vi.fn(() => false) });
    tap("Esc");
    await settle();
    expect(err).toHaveBeenCalled();
    expect(rig.calls).toHaveLength(0);
  });

  it("the Ctrl-C 600 ms hold still works and sends the byte over the WS", async () => {
    vi.useFakeTimers();
    const { send } = directBar();
    const c = (): HTMLElement => byId(m!.host, "kb-drive-key-C-c");
    press(c(), "pointerdown");
    press(c(), "pointerup");
    await act(async () => {
      vi.advanceTimersByTime(2000);
    });
    expect(send).not.toHaveBeenCalled();
    press(c(), "pointerdown");
    await act(async () => {
      vi.advanceTimersByTime(600);
    });
    expect(send.mock.calls.map((x) => x[0])).toEqual(["\x03"]);
  });

  it("the Left guard still confirms on claude, and declining sends nothing", async () => {
    const confirm = vi.fn(async () => false);
    const { send } = directBar({}, mkDrive({ harness: "claude", confirm }));
    tap("Left");
    await settle();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
    confirm.mockResolvedValueOnce(true);
    tap("Left");
    await settle();
    expect(send.mock.calls.map((x) => x[0])).toEqual(["\x1b[D"]);
  });

  it("TERMLEFT: on the direct bar, typed text lets Left through and Enter clears it", async () => {
    const confirm = vi.fn(async () => true);
    const drive = mkDrive({ harness: "claude", confirm });
    const { send, direct } = directBar({}, drive);
    direct.line.configure("claude", confirm, drive.termId);
    direct.line.feed("hello");
    tap("Left");
    await settle();
    expect(confirm).not.toHaveBeenCalled();
    expect(send.mock.calls.map((x) => x[0])).toEqual(["\x1b[D"]);
    tap("Enter");
    await settle();
    tap("Left");
    await settle();
    expect(confirm).toHaveBeenCalledTimes(1);
  });

  it("Enter is a CR on the WS; a typed /bg on claude asks first and only a yes sends it", async () => {
    const confirm = vi.fn(async () => false);
    const { send, direct } = directBar({}, mkDrive({ harness: "claude", confirm }));
    tap("Enter");
    expect(send.mock.calls.map((x) => x[0])).toEqual(["\r"]);
    expect(rig.calls).toHaveLength(0);
    send.mockClear();
    direct.line.feed("/bg");
    tap("Enter");
    await settle();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
    confirm.mockResolvedValueOnce(true);
    tap("Enter");
    await settle();
    expect(send.mock.calls.map((x) => x[0])).toEqual(["\r"]);
  });

  it("a bar tap never blurs the focused proxy and is default-prevented", () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    directBar();
    const ev = press(byId(m!.host, "kb-drive-key-Esc"), "pointerdown");
    expect(ev.defaultPrevented).toBe(true);
    expect(press(ctrl(), "pointerdown").defaultPrevented).toBe(true);
    expect(press(ctrl(), "mousedown").defaultPrevented).toBe(true);
    expect(ctrl().tabIndex).toBe(-1);
    expect(document.activeElement).toBe(ta);
    ta.remove();
  });

  it("direct typing: a sheet entry is still PASTED over REST, never entered", async () => {
    directBar();
    openCommands();
    const row = [...m!.host.querySelectorAll('[data-testid="kb-cmdp-row"]')].find(
      (r) => r.querySelector(".kb-cmdp__label")?.textContent === "/compact",
    ) as HTMLElement;
    click(row);
    await settle();
    // Drive calls only: an unrelated identity read may share the stubbed fetch.
    const drive = rig.calls.filter((c) => c.url.startsWith("/api/terms/"));
    expect(drive.map((c) => c.url)).toEqual(["/api/terms/abcd1234/paste"]);
    expect(drive[0].json).toMatchObject({ text: "/compact" });
    expect(drive[0].json?.enter).toBeUndefined();
  });
});

// PHIN3 - the Long key: only with the direct context (and a handler), no focus steal.
describe("KeyBar Long message key (PHIN3)", () => {
  function bar(withDirect: boolean, onLong?: () => void) {
    const line = createDirectLine();
    const direct: DirectInput = {
      send: vi.fn(() => true),
      mods: createStickyMods(() => 0),
      appCursor: () => false,
      harness: "omp",
      confirm: null,
      line,
    };
    m = mount(
      wrap(
        <DirectInputContext.Provider value={withDirect ? direct : null}>
          <KeyBar drive={mkDrive()} onCaption={vi.fn()} onLong={onLong} />
        </DirectInputContext.Provider>,
      ),
    );
  }
  it("is present with the context and a handler; pointerdown prevents default and calls onLong once", () => {
    const onLong = vi.fn();
    bar(true, onLong);
    const key = byId(m!.host, "kb-drive-key-long");
    expect(key.getAttribute("aria-label")).toBe("Write a long message");
    const ev = fingerTap(key);
    expect(ev.defaultPrevented).toBe(true);
    expect(onLong).toHaveBeenCalledTimes(1);
  });
  it("is absent without the direct context, and without a handler", () => {
    bar(false, vi.fn());
    expect(maybeById(m!.host, "kb-drive-key-long")).toBeNull();
    m!.unmount();
    bar(true, undefined);
    expect(maybeById(m!.host, "kb-drive-key-long")).toBeNull();
  });
});

// PHINPREF - Shift+Enter and the navigation keys: direct-mode raw WS bytes only.
describe("KeyBar PHINPREF direct-only keys", () => {
  function directBar(over: Partial<DirectInput> = {}, drive: Drive = mkDrive()) {
    const send = vi.fn((_d: string) => true);
    const line = createDirectLine();
    line.configure(drive.harness, drive.confirm);
    const direct: DirectInput = {
      send,
      mods: createStickyMods(),
      appCursor: () => false,
      harness: drive.harness,
      confirm: drive.confirm,
      line,
      ...over,
    };
    m = mount(
      wrap(
        <DirectInputContext.Provider value={direct}>
          <KeyBar drive={drive} onCaption={vi.fn()} onTyped={vi.fn()} />
        </DirectInputContext.Provider>,
      ),
    );
    return { direct, send };
  }
  const tap = (name: string) => fingerTap(byId(m!.host, `kb-drive-key-${name}`));

  it("Shift+Enter sends the CSI-u bytes once, with no REST call and the mirror untouched", async () => {
    const { send, direct } = directBar();
    direct.line.feed("hello");
    const btn = byId(m!.host, "kb-drive-key-shift-enter");
    expect(btn.getAttribute("aria-label")).toBe("New line without sending");
    expect(btn.textContent).toBe("S-Enter");
    const ev = tap("shift-enter");
    await settle();
    expect(ev.defaultPrevented).toBe(true);
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b[13;2u"]);
    expect(rig.calls).toHaveLength(0);
    expect(direct.line.text()).toBe("hello");
  });

  it("an armed Ctrl is consumed and Shift+Enter goes plain", () => {
    const { send, direct } = directBar();
    fingerTap(byId(m!.host, "kb-drive-key-ctrl"));
    tap("shift-enter");
    expect(direct.mods.getState()).toBe("off");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b[13;2u"]);
  });

  it("a typed /bg, then Shift+Enter, then Enter still asks the confirm", async () => {
    const confirm = vi.fn(async () => false);
    const { send, direct } = directBar({}, mkDrive({ harness: "claude", confirm }));
    direct.line.feed("/bg");
    tap("shift-enter");
    send.mockClear();
    tap("Enter");
    await settle();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(send).not.toHaveBeenCalled();
  });

  it("a refused send shows the failed toast", async () => {
    const err = vi.spyOn(toast, "err");
    directBar({ send: vi.fn(() => false) });
    tap("shift-enter");
    await settle();
    expect(err).toHaveBeenCalled();
  });

  it("Home, End, PgUp, PgDn and Delete send their bytes; Home and End follow application mode", () => {
    const a = directBar();
    for (const n of ["Home", "End", "PgUp", "PgDn", "Delete"]) tap(`nav-${n}`);
    expect(a.send.mock.calls.map((c) => c[0])).toEqual(["\x1b[H", "\x1b[F", "\x1b[5~", "\x1b[6~", "\x1b[3~"]);
    expect(rig.calls).toHaveLength(0);
    m?.unmount();
    const b = directBar({ appCursor: () => true });
    for (const n of ["Home", "End", "PgUp"]) tap(`nav-${n}`);
    expect(b.send.mock.calls.map((c) => c[0])).toEqual(["\x1bOH", "\x1bOF", "\x1b[5~"]);
  });

  it("an armed Ctrl is consumed by a nav key, which goes plain", () => {
    const { send, direct } = directBar();
    fingerTap(byId(m!.host, "kb-drive-key-ctrl"));
    tap("nav-Delete");
    expect(direct.mods.getState()).toBe("off");
    expect(send.mock.calls.map((c) => c[0])).toEqual(["\x1b[3~"]);
  });

  it("none of them exist without the direct context", () => {
    bar(mkDrive());
    expect(maybeById(m!.host, "kb-drive-key-shift-enter")).toBeNull();
    for (const n of ["Home", "End", "PgUp", "PgDn", "Delete"]) expect(maybeById(m!.host, `kb-drive-key-nav-${n}`)).toBeNull();
  });
});

// PHUI-TERM - the layout of the bar: Type directly pinned left, the keys scrolling, Enter pinned right.
describe("KeyBar PHUI-TERM layout", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  afterEach(() => {
    resetPhoneDirectPrefForTest();
    window.localStorage.clear();
  });

  const onAttach = vi.fn();
  const onPaste = vi.fn();
  function directBar(withDirect: boolean) {
    const direct: DirectInput = {
      send: vi.fn(() => true),
      mods: createStickyMods(() => 0),
      appCursor: () => false,
      harness: "omp",
      confirm: null,
      line: createDirectLine(),
    };
    m = mount(
      wrap(
        <DirectInputContext.Provider value={withDirect ? direct : null}>
          <KeyBar drive={mkDrive()} onCaption={vi.fn()} onLong={vi.fn()} onAttach={onAttach} onPaste={onPaste} />
        </DirectInputContext.Provider>,
      ),
    );
  }
  const bar = (): HTMLElement => byId(m!.host, "kb-drive-keybar");
  const keys = (): HTMLElement => byId(m!.host, "kb-drive-keys");

  it("Type directly is the first child of the bar, outside the scroller; Enter is the last, behind a hairline", () => {
    directBar(false);
    const kids = [...bar().children] as HTMLElement[];
    expect(kids[0].dataset.testid).toBe("kb-drive-direct-toggle");
    expect(kids[1]).toBe(keys());
    expect(kids[2].className).toContain("kb-drive__keysep");
    expect(kids[kids.length - 1].dataset.testid).toBe("kb-drive-key-Enter");
    expect(keys().contains(byId(m!.host, "kb-drive-direct-toggle"))).toBe(false);
    expect(keys().contains(byId(m!.host, "kb-drive-key-Enter"))).toBe(false);
  });

  it("ATTACH: with direct typing on, Attach and Paste stand right after the toggle, outside the scroller, so Esc still leads it", () => {
    directBar(true);
    const kids = [...bar().children] as HTMLElement[];
    expect(kids.slice(0, 4).map((k) => k.dataset.testid)).toEqual(["kb-drive-direct-toggle", "kb-drive-key-attach", "kb-drive-key-paste", "kb-drive-keys"]);
    expect(keys().querySelector("button")!.dataset.testid).toBe("kb-drive-key-Esc");
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    for (const [id, ran] of [["kb-drive-key-attach", onAttach], ["kb-drive-key-paste", onPaste]] as const) {
      ran.mockClear();
      const b = byId(m!.host, id);
      expect(b.tabIndex, id).toBe(-1);
      expect(fingerTap(b).defaultPrevented, id).toBe(true);
      expect(ran, id).toHaveBeenCalledTimes(1);
      expect(document.activeElement, id).toBe(ta);
    }
    expect(byId(m!.host, "kb-drive-key-paste").textContent).toBe("Paste");
    expect(byId(m!.host, "kb-drive-key-paste").getAttribute("aria-label")).toBe("Paste from the clipboard");
    expect(rig.calls).toHaveLength(0);
    ta.remove();
  });

  it("ATTACH: without direct typing neither exists (the composer has its own paperclip)", () => {
    directBar(false);
    expect(maybeById(m!.host, "kb-drive-key-attach")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-key-paste")).toBeNull();
  });

  it("the scrolling middle is Esc, Ctrl-C, the four arrows, Tab, S-Tab, Backspace, /, Ctrl-D, Ctrl-U in that order", () => {
    directBar(false);
    const ids = [...keys().querySelectorAll<HTMLElement>("button")].map((b) => b.dataset.testid);
    expect(ids).toEqual([
      "kb-drive-key-Esc",
      "kb-drive-key-C-c",
      "kb-drive-key-Left",
      "kb-drive-key-Down",
      "kb-drive-key-Up",
      "kb-drive-key-Right",
      "kb-drive-key-Tab",
      "kb-drive-key-S-Tab",
      "kb-drive-key-BSpace",
      "kb-drive-key-Slash",
      "kb-drive-key-C-d",
      "kb-drive-key-C-u",
    ]);
  });

  it("the arrows, Backspace, Enter, Type directly and Long are icon-only with a stable name AND title; no key label is a glyph", () => {
    directBar(true);
    for (const id of ["kb-drive-key-Left", "kb-drive-key-Down", "kb-drive-key-Up", "kb-drive-key-Right", "kb-drive-key-BSpace", "kb-drive-key-Enter", "kb-drive-direct-toggle", "kb-drive-key-long", "kb-drive-key-attach"]) {
      const b = byId(m!.host, id);
      expect(b.textContent, id).toBe("");
      expect(b.querySelector("svg"), id).not.toBeNull();
      expect(b.getAttribute("aria-label"), id).toBeTruthy();
      expect(b.getAttribute("title"), id).toBe(b.getAttribute("aria-label"));
    }
    for (const b of m!.host.querySelectorAll("button")) expect(b.textContent ?? "", b.dataset.testid).toMatch(/^[\x20-\x7e]*$/);
    // Word keys keep their words: that is a label, not an icon.
    expect(byId(m!.host, "kb-drive-key-C-c").textContent).toBe("Ctrl-C");
    expect(byId(m!.host, "kb-drive-key-Esc").textContent).toBe("Esc");
  });

  it("Type directly: one stable name, aria-pressed only while direct typing is EFFECTIVE, a paused state otherwise", () => {
    directBar(false);
    let t = byId(m!.host, "kb-drive-direct-toggle");
    expect(t.getAttribute("aria-label")).toBe("Type directly in the terminal");
    expect(t.getAttribute("aria-pressed")).toBe("false");
    expect(t.getAttribute("data-direct")).toBe("paused");
    m!.unmount();
    directBar(true);
    t = byId(m!.host, "kb-drive-direct-toggle");
    expect(t.getAttribute("aria-label")).toBe("Type directly in the terminal");
    expect(t.getAttribute("aria-pressed")).toBe("true");
    expect(t.getAttribute("data-direct")).toBe("on");
    // A tap flips the pref (never taking focus) and the name does not change.
    expect(fingerTap(t).defaultPrevented).toBe(true);
    t = byId(m!.host, "kb-drive-direct-toggle");
    expect(t.getAttribute("data-direct")).toBe("off");
    expect(t.getAttribute("aria-label")).toBe("Type directly in the terminal");
  });

  it("Enter is the accent key only while typing goes straight into the terminal", () => {
    directBar(false);
    expect(byId(m!.host, "kb-drive-key-Enter").getAttribute("data-primary")).toBeNull();
    m!.unmount();
    directBar(true);
    expect(byId(m!.host, "kb-drive-key-Enter").getAttribute("data-primary")).toBe("1");
  });
});
