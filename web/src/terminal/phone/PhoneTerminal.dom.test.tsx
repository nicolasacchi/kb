// @vitest-environment jsdom
// T17 — the phone view never resizes the grid, never sends a byte, never
// raises the soft keyboard and never owns the terminal's lifetime.

import { act, createElement, useState, type ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { DriveDock } from "./DriveDock";
import { tellQuotePlace } from "../quote/quotePlace";
import { TermRailContext } from "../rail/context";
import { __resetFitKept, keepFit } from "./fitKept";
import { KeyBar } from "./KeyBar";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { useDirectInput, type DirectInput } from "./directInput";
import { useRegisterGridActions, useRegisterMoreAction } from "./moreActions";
import { byId, maybeById, mkDrive, rigFetch, tap, type FetchRig } from "./driveTestkit";

vi.mock("../../components/ConfirmProvider", async (orig) => ({
  ...(await orig<typeof import("../../components/ConfirmProvider")>()),
  useConfirm: () => async () => true,
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
// The Conversation view's run host reads the shared identity; its fetch must not land in a test's exact list of requests.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => null,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;

const SCREEN_H = 510; // 30 rows x 17 px

interface Fake {
  term: PhoneTerm;
  calls: {
    open: ReturnType<typeof vi.fn>;
    resize: ReturnType<typeof vi.fn>;
    dispose: ReturnType<typeof vi.fn>;
    scrollLines: ReturnType<typeof vi.fn>;
  };
  textarea: HTMLTextAreaElement;
}

function screenEl(): HTMLElement {
  const el = document.createElement("div");
  el.className = "xterm";
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  screen.getBoundingClientRect = () =>
    ({ height: SCREEN_H, width: 867, top: 0, left: 0, right: 867, bottom: SCREEN_H, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  el.appendChild(screen);
  return el;
}

function fakeTerm(opened: boolean): Fake {
  const textarea = document.createElement("textarea");
  const calls = {
    open: vi.fn(),
    resize: vi.fn(),
    dispose: vi.fn(),
    scrollLines: vi.fn(),
  };
  const rows = ["alpha", "beta"];
  const state: { element: HTMLElement | undefined } = { element: opened ? screenEl() : undefined };
  const term = {
    rows: 30,
    cols: 120,
    get element(): HTMLElement | undefined {
      return state.element;
    },
    textarea,
    options: { fontSize: 12, disableStdin: false, scrollback: 20000 },
    buffer: {
      active: { viewportY: 5, baseY: 100, length: 130 },
      normal: {
        length: rows.length,
        getLine: (y: number) => ({ translateToString: () => rows[y] ?? "" }),
      },
    },
    open(parent: HTMLElement) {
      calls.open();
      const el = screenEl();
      state.element = el;
      parent.appendChild(el);
    },
    scrollLines: calls.scrollLines,
    scrollToBottom: vi.fn(),
    onScroll: () => ({ dispose: () => {} }),
    resize: calls.resize,
    dispose: calls.dispose,
  };
  return { term: term as unknown as PhoneTerm, calls, textarea };
}

let extraProps: Record<string, unknown> = {};
let streamOver: Record<string, unknown> = {};

function Harness(props: { term: PhoneTerm | null; hostRef: { current: HTMLDivElement | null } }) {
  const [mode, setMode] = useState<PhoneMode>("watch");
  return createElement(PhoneTerminal, {
    ...extraProps,
    term: props.term,
    profile: { cols: 120, rows: 30 },
    hostRef: props.hostRef,
    mode,
    onMode: setMode,
    stream: { phase: "live", applied: 4242, resets: 1, gaps: 0, ...streamOver },
    caption: "live",
  });
}

function mount(term: PhoneTerm | null) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const hostRef = { current: null as HTMLDivElement | null };
  act(() => root!.render(createElement(Harness, { term, hostRef })));
  return hostRef;
}

// PHIN3: direct typing is on by default; this suite's subject is mostly the read-only / REST path,
// so it starts from the stored opt-out. The "default on" describe clears the key itself, and
// `?direct=1` (which clears the opt-out) or setPhoneDirectPref(true) turn it on explicitly.
beforeEach(() => {
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
});

afterEach(() => {
  resetPhoneDirectPrefForTest();
  extraProps = {};
  streamOver = {};
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  window.localStorage.clear();
  __resetFitKept();
});

const q = (sel: string) => host!.querySelector(sel) as HTMLElement;
const click = (sel: string) =>
  act(() => {
    q(sel).click();
  });

/** PHUI-TERM: the font stepper and Full screen are rows of the More sheet. */
const openMore = (): void => click('[data-testid="kb-term-phone-more"]');

function ptr(type: string, id: number, x: number, y: number) {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, {
    pointerId: { value: id },
    clientX: { value: x },
    clientY: { value: y },
    pointerType: { value: "touch" },
  });
  act(() => {
    q("[data-kb-term-viewport]").dispatchEvent(ev);
  });
}

describe("PhoneTerminal", () => {
  it("opens a never-opened terminal exactly once into its host and publishes the test attributes", () => {
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    expect(f.calls.open).toHaveBeenCalledTimes(1);
    expect(hostRef.current).not.toBeNull();
    expect(f.term.element?.parentElement).toBe(hostRef.current);
    const vp = q("[data-kb-term-viewport]");
    expect(vp.getAttribute("data-kb-term-vy")).toBe("5");
    expect(vp.getAttribute("data-kb-term-base")).toBe("100");
    expect(vp.getAttribute("data-kb-term-len")).toBe("130");
    expect(vp.getAttribute("data-kb-term-font")).toBe("12");
    expect(vp.getAttribute("data-kb-term-cols")).toBe("120");
    expect(vp.getAttribute("data-kb-term-rows")).toBe("30");
    expect(vp.getAttribute("data-kb-term-sl")).toBe("0");
    expect(vp.getAttribute("data-kb-term-offset")).toBe("4242");
    expect(q("[data-kb-term-root]")).not.toBeNull();
  });

  it("TERMPERF: an owner that takes the stream element writes the offset itself; the view hands the element over once and never renders over it", () => {
    const seen: Array<HTMLElement | null> = [];
    extraProps = { onStreamEl: (el: HTMLElement | null) => void seen.push(el) };
    mount(fakeTerm(false).term);
    const vp = q("[data-kb-term-viewport]");
    expect(seen).toEqual([vp]);
    // `stream.applied` (4242) is not rendered: the owner's value is the only one.
    expect(vp.hasAttribute("data-kb-term-offset")).toBe(false);
    vp.setAttribute("data-kb-term-offset", "9000");
    // A render of the view (the More sheet opens) keeps it and does not hand the element over again.
    openMore();
    expect(q('[data-testid="kb-term-phone-more"]').getAttribute("aria-expanded")).toBe("true");
    expect(vp.getAttribute("data-kb-term-offset")).toBe("9000");
    expect(seen).toEqual([vp]);
  });

  it("fifty writes in one frame read the layout once, and the attributes hold what came last", () => {
    const written: Array<() => void> = [];
    const f = fakeTerm(false);
    Object.assign(f.term, {
      onWriteParsed: (cb: () => void) => {
        written.push(cb);
        return { dispose: () => void written.splice(written.indexOf(cb), 1) };
      },
    });
    mount(f.term);
    const frames: FrameRequestCallback[] = [];
    const raf = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => frames.push(cb));
    try {
      const reads = { pan: 0, width: 0 };
      Object.defineProperty(q(".kb-term-phone__wrap"), "scrollLeft", { configurable: true, get: () => ((reads.pan += 1), 40) });
      Object.defineProperty(q("[data-kb-term-viewport]"), "scrollWidth", { configurable: true, get: () => ((reads.width += 1), 0) });
      const active = f.term.buffer.active as unknown as { viewportY: number };
      act(() => {
        for (let i = 1; i <= 50; i += 1) {
          active.viewportY = i;
          for (const cb of written) cb();
        }
      });
      expect(reads).toEqual({ pan: 0, width: 0 });
      act(() => {
        for (const cb of frames.splice(0)) cb(0);
      });
      expect(reads).toEqual({ pan: 1, width: 0 });
      const vp = q("[data-kb-term-viewport]");
      expect(vp.getAttribute("data-kb-term-vy")).toBe("50");
      expect(vp.getAttribute("data-kb-term-sl")).toBe("40");
    } finally {
      raf.mockRestore();
    }
  });

  it("re-parents an already-opened terminal without opening it twice", () => {
    const f = fakeTerm(true);
    const old = document.createElement("div");
    old.appendChild(f.term.element as HTMLElement);
    const hostRef = mount(f.term);
    expect(f.calls.open).not.toHaveBeenCalled();
    expect(f.term.element?.parentElement).toBe(hostRef.current);
    expect(old.children).toHaveLength(0);
  });

  it("is read-only: stdin disabled, textarea cannot raise the keyboard", () => {
    const f = fakeTerm(false);
    mount(f.term);
    expect(f.term.options.disableStdin).toBe(true);
    expect(f.textarea.readOnly).toBe(true);
    expect(f.textarea.inputMode).toBe("none");
    expect(f.textarea.tabIndex).toBe(-1);
  });

  it("xterm's own textarea cannot take the focus from the input that has the soft keyboard, until the view is gone", () => {
    const f = fakeTerm(false);
    mount(f.term);
    document.body.appendChild(f.textarea);
    // What xterm does on every press.
    f.textarea.focus();
    expect(document.activeElement).not.toBe(f.textarea);
    act(() => root!.unmount());
    root = createRoot(host!);
    f.textarea.focus();
    expect(document.activeElement).toBe(f.textarea);
    f.textarea.remove();
  });

  it("never resizes the grid: mount, pinch, mode switch and font buttons", () => {
    const f = fakeTerm(false);
    const socket = { send: vi.fn() };
    mount(f.term);
    // Pinch out 1.6x: 12 -> 20.
    ptr("pointerdown", 1, 150, 300);
    ptr("pointerdown", 2, 250, 300);
    ptr("pointermove", 1, 110, 300);
    ptr("pointermove", 2, 270, 300);
    ptr("pointerup", 1, 110, 300);
    ptr("pointerup", 2, 270, 300);
    expect(f.term.options.fontSize).toBe(20);
    expect(q("[data-kb-term-viewport]").getAttribute("data-kb-term-font")).toBe("20");
    expect(window.localStorage.getItem("kb-term-phone-font")).toBe("20");
    // The More sheet stays open while the size is stepped (and across a mode switch).
    openMore();
    click('[data-testid="kb-term-phone-font-up"]');
    expect(f.term.options.fontSize).toBe(22);
    expect(q('[data-testid="kb-term-more-sheet"]')).not.toBeNull();
    expect(q('[data-testid="kb-term-phone-font-size"]').textContent).toBe("22 px");
    click('[data-testid="kb-term-phone-font-down"]');
    click('[data-testid="kb-term-phone-mode"]');
    expect(q('[data-testid="kb-term-read"]')).not.toBeNull();
    click('[data-testid="kb-term-phone-font-down"]');
    click('[data-testid="kb-term-read-watch"]');
    expect(q('[data-testid="kb-term-read"]')).toBeNull();
    expect(f.calls.resize).not.toHaveBeenCalled();
    expect(socket.send).not.toHaveBeenCalled();
    expect(f.calls.open).toHaveBeenCalledTimes(1);
    // cols/rows are the session grid, untouched by any of it.
    expect(f.term.cols).toBe(120);
    expect(f.term.rows).toBe(30);
  });

  it("a kept fit draws no larger than shows every column, and a pan does not outlive the grid that needed it", () => {
    // A cell of 0.6 of the text size, and a view 393 px wide.
    vi.stubGlobal(
      "OffscreenCanvas",
      class {
        getContext() {
          const ctx = {
            font: "",
            measureText: () => {
              const px = parseFloat(ctx.font);
              return { width: px * 0.6, fontBoundingBoxAscent: px, fontBoundingBoxDescent: px * 0.3 };
            },
          };
          return ctx;
        }
      },
    );
    const own = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 393 });
    try {
      keepFit("t-1", { width: 393, height: 800 });
      extraProps = { termId: "t-1" };
      const f = fakeTerm(false);
      (f.term as unknown as { cols: number }).cols = 54;
      mount(f.term);
      f.term.element!.querySelector(".xterm-screen")!.appendChild(Object.assign(document.createElement("div"), { className: "xterm-rows" }));
      expect(f.term.options.fontSize).toBe(12);
      q(".kb-term-phone__wrap").scrollLeft = 30;
      openMore();
      click('[data-testid="kb-term-phone-font-up"]');
      // 13 is what was chosen; 54 columns are whole at 12 until the grid is taken at 13.
      expect(q('[data-testid="kb-term-phone-font-size"]').textContent).toBe("13 px");
      expect(window.localStorage.getItem("kb-term-phone-font")).toBe("13");
      expect(f.term.options.fontSize).toBe(12);
      expect(q(".kb-term-phone__wrap").scrollLeft).toBe(0);
    } finally {
      if (own) Object.defineProperty(HTMLElement.prototype, "clientWidth", own);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
      vi.unstubAllGlobals();
    }
  });

  it("a vertical drag of 170 px scrolls exactly 10 lines (the lock distance included)", () => {
    const f = fakeTerm(false);
    mount(f.term);
    ptr("pointerdown", 1, 100, 100);
    ptr("pointermove", 1, 100, 110);
    for (let y = 120; y <= 270; y += 10) ptr("pointermove", 1, 100, y);
    const total = f.calls.scrollLines.mock.calls.reduce((n, c) => n + (c[0] as number), 0);
    expect(total).toBe(-10);
    ptr("pointerup", 1, 100, 270);
  });

  it("Watch stays mounted (hidden) while Read is open, so scroll position survives", () => {
    const f = fakeTerm(false);
    mount(f.term);
    click('[data-testid="kb-term-phone-mode"]');
    const watch = q(".kb-term-phone__watch");
    expect(watch.hidden).toBe(true);
    expect(f.term.element?.isConnected).toBe(true);
    click('[data-testid="kb-term-read-watch"]');
    expect(watch.hidden).toBe(false);
    expect(q("[data-kb-term-viewport]").getAttribute("data-kb-term-vy")).toBe("5");
  });

  it("long press switches to Read; a move past the lock distance cancels it", () => {
    vi.useFakeTimers();
    try {
      const f = fakeTerm(false);
      mount(f.term);
      ptr("pointerdown", 1, 100, 100);
      act(() => {
        vi.advanceTimersByTime(400);
      });
      expect(q('[data-testid="kb-term-read"]')).toBeNull();
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(q('[data-testid="kb-term-read"]')).not.toBeNull();
      ptr("pointerup", 1, 100, 100);
      click('[data-testid="kb-term-read-watch"]');
      ptr("pointerdown", 1, 100, 100);
      ptr("pointermove", 1, 100, 112);
      act(() => {
        vi.advanceTimersByTime(700);
      });
      expect(q('[data-testid="kb-term-read"]')).toBeNull();
      ptr("pointerup", 1, 100, 112);
    } finally {
      vi.useRealTimers();
    }
  });

  it("unmount detaches without disposing and hands the terminal back writable", () => {
    const f = fakeTerm(false);
    mount(f.term);
    act(() => root!.unmount());
    expect(f.calls.dispose).not.toHaveBeenCalled();
    expect(f.term.options.disableStdin).toBe(false);
    expect(f.textarea.readOnly).toBe(false);
    root = createRoot(host!);
  });

  it("removes every pointer and touch listener on unmount", () => {
    const f = fakeTerm(false);
    mount(f.term);
    const vp = q("[data-kb-term-viewport]");
    const spy = vi.spyOn(vp, "removeEventListener");
    act(() => root!.unmount());
    const removed = spy.mock.calls.map((c) => c[0]);
    for (const t of ["pointerdown", "pointermove", "pointerup", "pointercancel", "touchstart", "touchmove", "touchend"]) {
      expect(removed).toContain(t);
    }
    root = createRoot(host!);
  });

  it("swallows touch events in the capture phase so xterm never double-scrolls", () => {
    const f = fakeTerm(false);
    mount(f.term);
    const inner = q("[data-kb-term-viewport] .xterm");
    const seenAbove = vi.fn();
    q("[data-kb-term-root]").addEventListener("touchmove", seenAbove);
    const ev = new Event("touchmove", { bubbles: true, cancelable: true });
    act(() => {
      inner.dispatchEvent(ev);
    });
    expect(ev.defaultPrevented).toBe(true);
    expect(seenAbove).not.toHaveBeenCalled();
  });

  describe("full screen button (FUTERMFULL)", () => {
    const setFs = (enabled: boolean | undefined, request: boolean): void => {
      Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: enabled });
      if (request) {
        (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen = vi.fn(async () => {});
      } else {
        delete (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen;
      }
    };
    afterEach(() => {
      delete (document as unknown as Record<string, unknown>).fullscreenEnabled;
      delete (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen;
    });

    it("is absent where element fullscreen is not available (iPhone Safari, jsdom)", () => {
      setFs(undefined, false);
      mount(fakeTerm(true).term);
      openMore();
      expect(q('[data-testid="kb-term-phone-fullscreen"]')).toBeNull();
    });

    it("is absent when the document disables it, present when enabled and requestFullscreen exists", () => {
      setFs(false, true);
      mount(fakeTerm(true).term);
      openMore();
      expect(q('[data-testid="kb-term-phone-fullscreen"]')).toBeNull();
      act(() => root?.unmount());
      host?.remove();
      setFs(true, true);
      mount(fakeTerm(true).term);
      openMore();
      const btn = q('[data-testid="kb-term-phone-fullscreen"]');
      expect(btn).not.toBeNull();
      // PHUI-TERM: a full row of the More sheet, so the label is the whole phrase (no abbreviation).
      expect(btn.textContent).toBe("Full screen");
      expect(btn.hasAttribute("aria-pressed")).toBe(false);
    });

    it("asks the browser to show the whole page when tapped", () => {
      setFs(true, true);
      mount(fakeTerm(true).term);
      openMore();
      click('[data-testid="kb-term-phone-fullscreen"]');
      // The row closes the sheet, then toggles.
      expect(q('[data-testid="kb-term-more-sheet"]')).toBeNull();
      const req = (HTMLElement.prototype as unknown as { requestFullscreen: ReturnType<typeof vi.fn> }).requestFullscreen;
      expect(req).toHaveBeenCalledTimes(1);
      expect(req.mock.contexts[0]).toBe(document.documentElement);
    });
  });

  describe("FUMINPHONE a failed full screen says so", () => {
    afterEach(() => {
      vi.useRealTimers();
      delete (document as unknown as Record<string, unknown>).fullscreenEnabled;
      delete (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen;
    });

    it("a rejected requestFullscreen shows a caption instead of failing silently, and a later tap clears it", async () => {
      vi.useFakeTimers();
      Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
      (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen = vi.fn(async () => {
        throw new Error("denied");
      });
      mount(fakeTerm(true).term);
      expect(q('[data-testid="kb-term-phone-fs-note"]')).toBeNull();
      openMore();
      click('[data-testid="kb-term-phone-fullscreen"]');
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      const note = q('[data-testid="kb-term-phone-fs-note"]');
      expect(note).not.toBeNull();
      expect(note.textContent).toMatch(/full screen/i);
      expect(note.getAttribute("role")).toBe("status");
      openMore();
      click('[data-testid="kb-term-phone-fullscreen"]');
      expect(q('[data-testid="kb-term-phone-fs-note"]')).toBeNull();
    });

    it("no caption when the browser did enter full screen", async () => {
      vi.useFakeTimers();
      Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
      let fsEl: Element | null = null;
      Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => fsEl });
      (HTMLElement.prototype as unknown as Record<string, unknown>).requestFullscreen = vi.fn(async function (this: Element) {
        fsEl = this;
        document.dispatchEvent(new Event("fullscreenchange"));
      });
      mount(fakeTerm(true).term);
      openMore();
      click('[data-testid="kb-term-phone-fullscreen"]');
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(q('[data-testid="kb-term-phone-fs-note"]')).toBeNull();
      act(() => {
        fsEl = null;
        document.dispatchEvent(new Event("fullscreenchange"));
      });
      delete (document as unknown as Record<string, unknown>).fullscreenElement;
    });
  });

  it("carries ONE visible title: the bar's (the Sheet's is name-only)", () => {
    mount(fakeTerm(true).term);
    expect(q(".kb-term-phone__title").textContent).toBe("Terminal");
  });

  describe("FUTERMPOLISH sheet polish", () => {
    it("W6a: the title row names the harness; the state caption is a visually hidden status inside the bar, not a row", () => {
      extraProps = { harness: "claude" };
      mount(fakeTerm(true).term);
      expect(q('[data-testid="kb-term-phone-title"]').textContent).toBe("claude");
      const caption = q('[data-testid="kb-term-caption"]');
      expect(caption.textContent).toBe("live");
      expect(caption.closest(".kb-term-phone__bar")).not.toBeNull();
      expect(caption.className).toContain("kb-term__sr");
      expect(q(".kb-term-phone__sub")).toBeNull();
    });

    it("W6a: the title falls back to Terminal without a harness", () => {
      mount(fakeTerm(true).term);
      expect(q(".kb-term-phone__title").textContent).toBe("Terminal");
    });

    describe("W6e: a grid wider than the screen says so in Watch", () => {
      const sizes = { viewport: 867, wrap: 360 };
      const protoSW = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollWidth");
      const protoCW = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
      const set = (): void => {
        Object.defineProperty(HTMLElement.prototype, "scrollWidth", {
          configurable: true,
          get(this: HTMLElement) {
            return this.hasAttribute("data-kb-term-viewport") ? sizes.viewport : 0;
          },
        });
        Object.defineProperty(HTMLElement.prototype, "clientWidth", {
          configurable: true,
          get(this: HTMLElement) {
            return this.classList.contains("kb-term-phone__wrap") ? sizes.wrap : 0;
          },
        });
      };
      afterEach(() => {
        if (protoSW) Object.defineProperty(HTMLElement.prototype, "scrollWidth", protoSW);
        else delete (HTMLElement.prototype as unknown as Record<string, unknown>).scrollWidth;
        if (protoCW) Object.defineProperty(HTMLElement.prototype, "clientWidth", protoCW);
        else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
      });

      it("a grid wider than the wrapper puts a dot on More, says so in the status line and in the More sheet", () => {
        sizes.viewport = 867;
        sizes.wrap = 360;
        set();
        mount(fakeTerm(true).term);
        expect(q('[data-testid="kb-term-phone-more"]').getAttribute("data-cropped")).toBe("1");
        click(".kb-term-phone__nameblock");
        expect(q('[data-testid="kb-term-phone-cropped"]').textContent).toBe("cropped");
        click(".kb-term-phone__nameblock");
        openMore();
        expect(q('[data-testid="kb-term-more-live"]').textContent).toBe("Terminal is cropped");
        expect(q('[data-testid="kb-term-more-live"]').getAttribute("aria-live")).toBe("polite");
      });

      it("no dot, no status word and an empty live region when the whole grid fits the screen", () => {
        sizes.viewport = 360;
        sizes.wrap = 360;
        set();
        mount(fakeTerm(true).term);
        expect(q('[data-testid="kb-term-phone-more"]').getAttribute("data-cropped")).toBeNull();
        click(".kb-term-phone__nameblock");
        expect(q('[data-testid="kb-term-phone-cropped"]')).toBeNull();
        click(".kb-term-phone__nameblock");
        openMore();
        expect(q('[data-testid="kb-term-more-live"]').textContent).toBe("");
      });

      it("shows no cropped state in Read (the text reflows)", () => {
        sizes.viewport = 867;
        sizes.wrap = 360;
        set();
        mount(fakeTerm(true).term);
        click('[data-testid="kb-term-phone-mode"]');
        expect(q('[data-testid="kb-term-phone-more"]').getAttribute("data-cropped")).toBeNull();
      });
    });

    it("W6f: the drive slot is told whether the sheet is in full screen (it folds its controls row then)", () => {
      const seen: boolean[] = [];
      extraProps = {
        renderDrive: (api: { fullscreen: boolean }) => {
          seen.push(api.fullscreen);
          return null;
        },
      };
      mount(fakeTerm(true).term);
      expect(seen.length).toBeGreaterThan(0);
      expect(seen.every((v) => v === false)).toBe(true);
    });
  });
});

// PHIN0 - direct typing pref. Opted out (stored 0) = the read-only view, no new DOM.
describe("PHIN0 direct typing flag", () => {
  const setSearch = (s: string): void => window.history.replaceState(null, "", `/${s}`);
  afterEach(() => {
    setSearch("");
    window.sessionStorage.clear();
  });
  const proxy = (): HTMLElement | null => host!.querySelector("[data-kb-term-input]");
  const strip = (): HTMLElement | null => host!.querySelector('[data-testid="kb-term-input-debug"]');

  it("flag off: no proxy, no strip, xterm stays read-only, nothing written to storage", () => {
    const send = vi.fn(() => true);
    extraProps = { sendInput: send };
    const f = fakeTerm(false);
    mount(f.term);
    expect(proxy()).toBeNull();
    expect(strip()).toBeNull();
    expect(f.term.options.disableStdin).toBe(true);
    expect(f.textarea.readOnly).toBe(true);
    expect(window.localStorage.getItem("kb.term.phoneVariant")).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });

  it("flag off: a still tap + click focuses nothing", () => {
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    ptr("pointerdown", 1, 20, 20);
    ptr("pointerup", 1, 20, 20);
    act(() => {
      q("[data-kb-term-viewport]").dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(document.activeElement?.tagName).toBe("BODY");
  });

  it("flag on without a sendInput renders nothing new", () => {
    setSearch("?direct=1");
    mount(fakeTerm(false).term);
    expect(proxy()).toBeNull();
  });

  it("flag on: the proxy lives inside the viewport, xterm stays read-only, unmount removes it", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    const f = fakeTerm(false);
    mount(f.term);
    const p = proxy();
    expect(p).not.toBeNull();
    expect(q("[data-kb-term-viewport]").contains(p)).toBe(true);
    expect(f.term.options.disableStdin).toBe(true);
    expect(f.textarea.readOnly).toBe(true);
    expect(f.textarea.inputMode).toBe("none");
    // ?direct=1 clears the stored opt-out: default on again.
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();
    expect(strip()).toBeNull();
    act(() => root!.unmount());
    expect(document.querySelector("[data-kb-term-input]")).toBeNull();
    root = createRoot(host!);
  });

  it("More opened by a tap closes back to the input that kept the keyboard; opened with the keyboard on its button, back to that button", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    const more = q('[data-testid="kb-term-phone-more"]');
    const sheet = (): HTMLElement | null => host!.querySelector('[data-testid="kb-term-more-sheet"]');
    // A tap never takes the focus from the input (the soft keyboard stays up).
    act(() => (proxy() as HTMLElement).focus());
    openMore();
    expect(sheet()).not.toBeNull();
    click('[data-testid="kb-term-more-scrim"]');
    expect(sheet()).toBeNull();
    expect(document.activeElement).toBe(proxy());
    // A keyboard reader comes to More from the input (F6) and presses it.
    act(() => more.focus());
    openMore();
    expect(sheet()).not.toBeNull();
    click('[data-testid="kb-term-more-scrim"]');
    expect(sheet()).toBeNull();
    expect(document.activeElement).toBe(more);
  });

  it("F6 on the title bar gives the keyboard to the proxy, never to xterm's own textarea, which the phone has made read-only", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    const f = fakeTerm(false);
    mount(f.term);
    // xterm's textarea where xterm mounts it: inside the viewport, ahead of the proxy.
    f.textarea.className = "xterm-helper-textarea";
    q("[data-kb-term-viewport]").prepend(f.textarea);
    expect(f.textarea.readOnly).toBe(true);
    expect(f.textarea.compareDocumentPosition(proxy() as HTMLElement) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const more = q('[data-testid="kb-term-phone-more"]');
    act(() => more.focus());
    const ev = new KeyboardEvent("keydown", { key: "F6", bubbles: true, cancelable: true });
    act(() => void more.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(proxy());
  });

  it("flag on: a still tap + click focuses the proxy; typing reaches sendInput", () => {
    setSearch("?direct=1");
    const send = vi.fn(() => true);
    extraProps = { sendInput: send };
    mount(fakeTerm(false).term);
    ptr("pointerdown", 1, 20, 20);
    ptr("pointerup", 1, 20, 20);
    expect(document.activeElement).not.toBe(proxy());
    act(() => {
      q("[data-kb-term-viewport]").dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    expect(document.activeElement).toBe(proxy());
    const el = proxy() as HTMLTextAreaElement;
    act(() => {
      el.value = "ok";
      el.dispatchEvent(new InputEvent("input", { inputType: "insertText", bubbles: true }));
    });
    expect(send).toHaveBeenCalledWith("ok");
  });

  it("flag on: entering Read takes the proxy (and the keyboard) away", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    const el = proxy() as HTMLTextAreaElement;
    act(() => el.focus());
    expect(document.activeElement).toBe(el);
    click('[data-testid="kb-term-phone-mode"]');
    expect(proxy()).toBeNull();
    expect(document.activeElement).not.toBe(el);
    click('[data-testid="kb-term-phone-mode"]');
    expect(proxy()).not.toBeNull();
  });

  it("?inputdebug=1 shows the strip; changing a variant axis remounts the proxy and remembers only the variant", () => {
    setSearch("?direct=1&inputdebug=1");
    const send = vi.fn(() => true);
    extraProps = { sendInput: send };
    mount(fakeTerm(false).term);
    expect(strip()).not.toBeNull();
    const before = proxy();
    const el = before as HTMLTextAreaElement;
    act(() => {
      el.value = "hunter2";
      el.dispatchEvent(new InputEvent("input", { inputType: "insertText", bubbles: true }));
    });
    expect(q('[data-testid="kb-term-input-debug-log"]').textContent).toContain("hunter2");
    const sel = q('[data-testid="kb-term-input-variant-attrs"]') as HTMLSelectElement;
    act(() => {
      sel.value = "input-url";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const after = proxy();
    expect(after).not.toBe(before);
    expect(after?.getAttribute("type")).toBe("url");
    expect(JSON.parse(window.localStorage.getItem("kb.term.phoneVariant")!)).toEqual({ send: "every", sentinel: "none", attrs: "input-url" });
    const all = JSON.stringify([...Object.entries(window.localStorage), ...Object.entries(window.sessionStorage)]);
    expect(all).not.toContain("hunter2");
    expect(location.href).not.toContain("hunter2");
  });
});

// PHIN1 - cursor-follow rides the direct-typing pref and the proxy's focus; off = no footprint.
describe("PHIN1 cursor-follow wiring", () => {
  const setSearch = (s: string): void => window.history.replaceState(null, "", `/${s}`);
  const proxy = (): HTMLTextAreaElement | null => host!.querySelector("[data-kb-term-input]");
  const added: string[] = [];
  const removed: string[] = [];

  function installVV(): void {
    added.length = 0;
    removed.length = 0;
    const vv = {
      height: 600,
      width: 400,
      offsetTop: 0,
      offsetLeft: 0,
      addEventListener: (t: string) => void added.push(t),
      removeEventListener: (t: string) => void removed.push(t),
    };
    Object.defineProperty(window, "visualViewport", { configurable: true, value: vv });
  }

  afterEach(() => {
    setSearch("");
    Reflect.deleteProperty(window, "visualViewport");
    window.sessionStorage.clear();
  });

  it("flag off: only the existing keyboard-height sync listens to the visual viewport, and the wrapper gets no offset", () => {
    installVV();
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    expect(added).toEqual(["resize", "scroll"]);
    expect(q(".kb-term-phone__wrap").style.marginBottom).toBe("");
    expect(proxy()).toBeNull();
  });

  it("flag on, proxy not focused: still no follow listener", () => {
    installVV();
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    expect(proxy()).not.toBeNull();
    expect(added).toEqual(["resize", "scroll"]);
  });

  it("flag on + proxy focus enables the follow (its own resize + scroll listeners); blur removes them", () => {
    installVV();
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    act(() => proxy()!.focus());
    expect(added).toEqual(["resize", "scroll", "resize", "scroll"]);
    expect(removed).toEqual([]);
    act(() => proxy()!.blur());
    expect(removed).toEqual(["resize", "scroll"]);
    expect(q(".kb-term-phone__wrap").style.marginBottom).toBe("");
  });

  it("entering Read while the proxy is focused tears the follow down", () => {
    installVV();
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    act(() => proxy()!.focus());
    expect(added).toHaveLength(4);
    click('[data-testid="kb-term-phone-mode"]');
    expect(removed).toEqual(["resize", "scroll"]);
    // back in Watch the proxy is a fresh, unfocused element: no stale follow
    click('[data-testid="kb-term-phone-mode"]');
    expect(added).toHaveLength(4);
  });
});

describe("BSTATE: the phone state overlay", () => {
  it("renders in the watch region while reconnecting, with Reconnect now wired to the prop", () => {
    const onReconnect = vi.fn();
    extraProps = { onReconnect, announce: "Reconnecting" };
    streamOver = { phase: "reconnecting" };
    mount(fakeTerm(true).term);
    const watch = q(".kb-term-phone__watch");
    const overlay = watch.querySelector('[data-testid="kb-term-overlay"]');
    expect(overlay).not.toBeNull();
    expect(watch.querySelector('[data-testid="kb-term-announce"]')!.textContent).toBe("Reconnecting");
    click('[data-testid="kb-term-overlay-action"]');
    expect(onReconnect).toHaveBeenCalledTimes(1);
  });

  it("renders no overlay node while live", () => {
    mount(fakeTerm(true).term);
    expect(host!.querySelector('[data-testid="kb-term-overlay"]')).toBeNull();
    expect(host!.querySelectorAll('[data-testid="kb-term-announce"]')).toHaveLength(1);
  });
});

// PHIN2 - the key bar rides the proxy's WS path only while direct typing is on.
describe("PHIN2 key bar routing and the sticky Ctrl latch", () => {
  const setSearch = (s: string): void => window.history.replaceState(null, "", `/${s}`);
  let rig: FetchRig;
  const proxy = (): HTMLTextAreaElement => host!.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
  const bar = (): HTMLElement => byId(host!, "kb-drive-keybar");
  const withBar = (send: (d: string) => boolean): void => {
    extraProps = {
      sendInput: send,
      renderDrive: () => createElement(KeyBar, { drive: mkDrive(), onCaption: () => undefined }),
    };
  };
  const ctrl = (): HTMLElement => byId(host!, "kb-drive-key-ctrl");
  afterEach(() => {
    setSearch("");
    vi.unstubAllGlobals();
  });
  const settle = async (): Promise<void> => {
    for (let i = 0; i < 4; i += 1) await act(async () => Promise.resolve());
  };

  it("pref off: the bar uses REST, shows no Ctrl latch and never touches sendInput", async () => {
    rig = rigFetch();
    const send = vi.fn(() => true);
    withBar(send);
    mount(fakeTerm(false).term);
    expect(maybeById(host!, "kb-drive-key-ctrl")).toBeNull();
    tap(byId(bar(), "kb-drive-key-Esc"));
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
    expect(send).not.toHaveBeenCalled();
  });

  it("pref on: a bar key is one WS frame, no REST, and the proxy keeps focus", async () => {
    setSearch("?direct=1");
    rig = rigFetch();
    const send = vi.fn(() => true);
    withBar(send);
    mount(fakeTerm(false).term);
    act(() => proxy().focus());
    tap(byId(bar(), "kb-drive-key-Esc"));
    tap(byId(bar(), "kb-drive-key-Up"));
    await settle();
    expect(send.mock.calls).toEqual([["\x1b"], ["\x1b[A"]]);
    expect(rig.calls).toHaveLength(0);
    expect(document.activeElement).toBe(proxy());
  });

  it("an armed bar Ctrl applies to the next soft-keyboard character, then un-presses", () => {
    setSearch("?direct=1");
    const send = vi.fn(() => true);
    withBar(send);
    mount(fakeTerm(false).term);
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
    tap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    expect(ctrl().dataset.mod).toBe("armed");
    act(() => {
      const el = proxy();
      el.value = "c";
      el.dispatchEvent(new InputEvent("input", { inputType: "insertText", bubbles: true }));
    });
    expect(send).toHaveBeenCalledWith("\x03");
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("proxy blur releases an armed latch", () => {
    setSearch("?direct=1");
    withBar(vi.fn(() => true));
    mount(fakeTerm(false).term);
    act(() => proxy().focus());
    tap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    act(() => proxy().blur());
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("entering Read releases an armed latch", () => {
    setSearch("?direct=1");
    withBar(vi.fn(() => true));
    mount(fakeTerm(false).term);
    tap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    click('[data-testid="kb-term-phone-mode"]');
    expect(maybeById(host!, "kb-drive-key-ctrl")).toBeNull();
    click('[data-testid="kb-term-phone-mode"]');
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("a stream that is no longer live releases the latch", () => {
    setSearch("?direct=1");
    withBar(vi.fn(() => true));
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    tap(ctrl());
    expect(ctrl().getAttribute("aria-pressed")).toBe("true");
    streamOver = { phase: "reconnecting" };
    act(() => root!.render(createElement(Harness, { term: f.term, hostRef })));
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });

  it("a refused WS send (not live) toasts and releases the latch", async () => {
    setSearch("?direct=1");
    withBar(vi.fn(() => false));
    mount(fakeTerm(false).term);
    tap(ctrl());
    tap(byId(bar(), "kb-drive-key-Esc"));
    await settle();
    expect(ctrl().getAttribute("aria-pressed")).toBe("false");
  });
});

describe("PHINPREF the pref flips live, without a remount", () => {
  const proxy = (): HTMLElement | null => host!.querySelector("[data-kb-term-input]");
  const ctrl = (): HTMLElement | null => maybeById(host!, "kb-drive-key-ctrl");
  const withBar = (send: (d: string) => boolean): void => {
    extraProps = {
      sendInput: send,
      renderDrive: () => createElement(KeyBar, { drive: mkDrive(), onCaption: () => undefined }),
    };
  };
  afterEach(() => {
    window.history.replaceState(null, "", "/");
    vi.unstubAllGlobals();
  });

  it("off: no proxy and no Ctrl; on: both appear on the SAME mounted tree; off again removes them and releases the latch", async () => {
    rigFetch();
    withBar(vi.fn(() => true));
    mount(fakeTerm(false).term);
    const viewport = q("[data-kb-term-viewport]");
    expect(proxy()).toBeNull();
    expect(ctrl()).toBeNull();

    act(() => setPhoneDirectPref(true));
    expect(proxy()).not.toBeNull();
    expect(ctrl()).not.toBeNull();
    // the view was not remounted
    expect(q("[data-kb-term-viewport]")).toBe(viewport);
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();

    tap(ctrl()!);
    expect(ctrl()!.getAttribute("aria-pressed")).toBe("true");

    act(() => setPhoneDirectPref(false));
    expect(proxy()).toBeNull();
    expect(ctrl()).toBeNull();
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");

    // the latch did not survive the flip
    act(() => setPhoneDirectPref(true));
    expect(ctrl()!.getAttribute("aria-pressed")).toBe("false");
  });

  it("turning the pref off resets the shared line mirror", async () => {
    rigFetch();
    let seen: DirectInput | null = null;
    const Probe = (): null => {
      seen = useDirectInput();
      return null;
    };
    extraProps = { sendInput: vi.fn(() => true), renderDrive: () => createElement(Probe) };
    mount(fakeTerm(false).term);
    act(() => setPhoneDirectPref(true));
    const direct = seen as DirectInput | null;
    expect(direct).not.toBeNull();
    act(() => direct!.line.feed("/bg"));
    expect(direct!.line.text()).toBe("/bg");
    act(() => setPhoneDirectPref(false));
    act(() => setPhoneDirectPref(true));
    expect(direct!.line.text()).toBe("");
    // Let the mount's own async work land on THIS test's fetch rig, not the next one's.
    for (let i = 0; i < 4; i += 1) await act(async () => Promise.resolve());
  });

  it("off: the key bar is the REST one again", async () => {
    const rig = rigFetch();
    const send = vi.fn(() => true);
    withBar(send);
    mount(fakeTerm(false).term);
    act(() => setPhoneDirectPref(true));
    act(() => setPhoneDirectPref(false));
    tap(byId(host!, "kb-drive-key-Esc"));
    for (let i = 0; i < 4; i += 1) await act(async () => Promise.resolve());
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
    expect(send).not.toHaveBeenCalled();
  });
});

// PHIN3 - direct typing is the default: no stored value means the proxy is mounted, the inline
// composer is not, and the stored opt-out brings the composer back, live, without a remount.
describe("PHIN3 direct typing by default", () => {
  const proxy = (): HTMLElement | null => host!.querySelector("[data-kb-term-input]");
  beforeEach(() => {
    window.localStorage.removeItem("kb.term.phoneDirect");
    resetPhoneDirectPrefForTest();
    window.history.replaceState(null, "", "/");
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
  const settle = async (): Promise<void> => {
    for (let i = 0; i < 4; i += 1) await act(async () => Promise.resolve());
  };
  const wrap = (children: ReactNode): ReactNode => createElement(QueryClientProvider, { client: new QueryClient() }, children);

  it("fresh storage: the proxy is present and the dock has no inline composer", async () => {
    rigFetch();
    extraProps = {
      sendInput: vi.fn(() => true),
      renderDrive: () => wrap(createElement(DriveDock, { termId: "abcd1234", harness: "omp", viewer: null, row: undefined, measure: () => null })),
    };
    mount(fakeTerm(false).term);
    await settle();
    expect(proxy()).not.toBeNull();
    expect(maybeById(host!, "kb-drive-composer")).toBeNull();
    expect(maybeById(host!, "kb-drive-key-long")).not.toBeNull();
  });

  it("a stored 0: no proxy, the inline composer is back, and no Long key", async () => {
    window.localStorage.setItem("kb.term.phoneDirect", "0");
    rigFetch();
    extraProps = {
      sendInput: vi.fn(() => true),
      renderDrive: () => wrap(createElement(DriveDock, { termId: "abcd1234", harness: "omp", viewer: null, row: undefined, measure: () => null })),
    };
    mount(fakeTerm(false).term);
    await settle();
    expect(proxy()).toBeNull();
    expect(maybeById(host!, "kb-drive-composer")).not.toBeNull();
    expect(maybeById(host!, "kb-drive-key-long")).toBeNull();
  });

  it("flipping the pref swaps proxy and composer live, both ways, on the same mounted tree", async () => {
    rigFetch();
    extraProps = {
      sendInput: vi.fn(() => true),
      renderDrive: () => wrap(createElement(DriveDock, { termId: "abcd1234", harness: "omp", viewer: null, row: undefined, measure: () => null })),
    };
    mount(fakeTerm(false).term);
    await settle();
    const viewport = q("[data-kb-term-viewport]");
    expect(maybeById(host!, "kb-drive-composer")).toBeNull();
    act(() => setPhoneDirectPref(false));
    expect(proxy()).toBeNull();
    expect(maybeById(host!, "kb-drive-composer")).not.toBeNull();
    act(() => setPhoneDirectPref(true));
    expect(proxy()).not.toBeNull();
    expect(maybeById(host!, "kb-drive-composer")).toBeNull();
    expect(q("[data-kb-term-viewport]")).toBe(viewport);
  });

  it("on but no sendInput (the proxy cannot run): the composer stays mounted", async () => {
    rigFetch();
    extraProps = {
      renderDrive: () => wrap(createElement(DriveDock, { termId: "abcd1234", harness: "omp", viewer: null, row: undefined, measure: () => null })),
    };
    mount(fakeTerm(false).term);
    await settle();
    expect(proxy()).toBeNull();
    expect(maybeById(host!, "kb-drive-composer")).not.toBeNull();
    expect(maybeById(host!, "kb-drive-key-long")).toBeNull();
  });
});

// PHONEMIN2 - the typed-text mirrors (the proxy core's value and the shared line) describe text the
// socket that carried it saw. When the stream leaves "live" they are forgotten, once per transition.
describe("PHONEMIN2 reconnect forgets the typed-line mirror", () => {
  const proxy = (): HTMLTextAreaElement => host!.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
  let direct: DirectInput | null = null;
  const Probe = (): null => {
    const d = useDirectInput();
    if (d) direct = d;
    return null;
  };
  beforeEach(() => {
    direct = null;
    window.localStorage.removeItem("kb.term.phoneDirect");
    resetPhoneDirectPrefForTest();
    window.history.replaceState(null, "", "/");
    extraProps = { sendInput: vi.fn(() => true), renderDrive: () => createElement(Probe) };
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });
  const type = (v: string): void => {
    act(() => {
      proxy().value = v;
      proxy().dispatchEvent(new InputEvent("input", { inputType: "insertText", bubbles: true }));
    });
  };
  const setPhase = (f: Fake, hostRef: { current: HTMLDivElement | null }, phase: string): void => {
    streamOver = { phase };
    act(() => root!.render(createElement(Harness, { term: f.term, hostRef })));
  };

  it("live -> reconnecting -> live: the line is empty, the latch released, and a Backspace guard has nothing stale", () => {
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    type("abc");
    expect(direct!.line.text()).toBe("abc");
    act(() => direct!.mods.tap());
    expect(direct!.mods.getState()).toBe("armed");
    setPhase(f, hostRef, "reconnecting");
    expect(direct!.line.text()).toBe("");
    expect(direct!.mods.getState()).toBe("off");
    setPhase(f, hostRef, "live");
    expect(direct!.line.text()).toBe("");
    // typing after the reconnect is mirrored afresh
    type("x");
    expect(direct!.line.text()).toBe("x");
  });

  it("resets once per transition: further renders while not live leave a newer line alone", () => {
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    type("abc");
    setPhase(f, hostRef, "reconnecting");
    expect(direct!.line.text()).toBe("");
    act(() => direct!.line.feed("k"));
    setPhase(f, hostRef, "reconnecting");
    setPhase(f, hostRef, "ended");
    expect(direct!.line.text()).toBe("k");
  });

  it("the proxy element itself is reset too (its resting value is restored)", () => {
    window.localStorage.setItem("kb.term.phoneVariant", JSON.stringify({ send: "every", sentinel: "zwsp", attrs: "textarea" }));
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    const el = proxy();
    const rest = el.value;
    act(() => {
      el.value = `${rest}stale`;
    });
    setPhase(f, hostRef, "reconnecting");
    expect(proxy().value).toBe(rest);
  });

  it("a drop while in Read mode also forgets the line: a later Watch does not trust it", () => {
    const f = fakeTerm(false);
    const hostRef = mount(f.term);
    type("abc");
    const line = direct!.line;
    click('[data-testid="kb-term-phone-mode"]');
    expect(host!.querySelector("[data-kb-term-input]")).toBeNull();
    setPhase(f, hostRef, "reconnecting");
    expect(line.text()).toBe("");
  });
});

// PHUI-TERM - the More sheet inside the phone panel: it never takes the soft keyboard away, and it is
// reached through ONE title-bar button with the host's End request and rows wired in.
describe("PHUI-TERM More sheet in the panel", () => {
  const setSearch = (s: string): void => window.history.replaceState(null, "", `/${s}`);
  const proxy = (): HTMLTextAreaElement | null => host!.querySelector("[data-kb-term-input]");
  afterEach(() => {
    setSearch("");
    window.sessionStorage.clear();
  });
  const more = (): HTMLElement => q('[data-testid="kb-term-phone-more"]');
  const sheet = (): HTMLElement | null => host!.querySelector('[data-testid="kb-term-more-sheet"]');

  it("with direct typing on and the proxy focused, opening More leaves the proxy focused and the viewport variable untouched; closing hands it back", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    const el = proxy()!;
    act(() => el.focus());
    expect(document.activeElement).toBe(el);
    const root = q("[data-kb-term-root]");
    const vvh = root.style.getPropertyValue("--kb-term-vvh");
    // The press on the More button itself cannot take focus either (its mousedown is cancelled).
    expect(more().dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }))).toBe(false);
    click('[data-testid="kb-term-phone-more"]');
    expect(sheet()).not.toBeNull();
    expect(more().getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(el);
    expect(root.style.getPropertyValue("--kb-term-vvh")).toBe(vvh);
    click('[data-testid="kb-term-more-scrim"]');
    expect(sheet()).toBeNull();
    expect(more().getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(el);
  });

  it("without direct typing the panel takes focus on open and the More button gets it back on close", () => {
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    expect(document.activeElement).toBe(sheet());
    click('[data-testid="kb-term-phone-more"]');
    expect(sheet()).toBeNull();
    expect(document.activeElement).toBe(more());
  });

  it("PHUIPOL2: Escape on a focused row closes the sheet and returns focus to the More button (no proxy)", () => {
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    const row = host!.querySelector<HTMLElement>('[data-testid="kb-term-more-guide"]')!;
    act(() => row.focus());
    expect(document.activeElement).toBe(row);
    act(() => {
      row.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(sheet()).toBeNull();
    expect(document.activeElement).toBe(more());
  });

  it("PHUIPOL2: Escape with direct typing on hands focus to the proxy", () => {
    setSearch("?direct=1");
    extraProps = { sendInput: vi.fn(() => true) };
    mount(fakeTerm(false).term);
    const el = proxy()!;
    act(() => el.focus());
    click('[data-testid="kb-term-phone-more"]');
    act(() => {
      sheet()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(sheet()).toBeNull();
    expect(document.activeElement).toBe(el);
  });

  it("the More button toggles the sheet", () => {
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    expect(sheet()).not.toBeNull();
    click('[data-testid="kb-term-phone-more"]');
    expect(sheet()).toBeNull();
  });

  it("End terminal is the host's request and the host's rows ride in: both closed the sheet first", () => {
    const onRequestEnd = vi.fn();
    const onSelect = vi.fn();
    extraProps = { onRequestEnd, menuItems: [{ id: "h", label: "Host row", icon: "Info", onSelect }] };
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-item-h"]');
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(sheet()).toBeNull();
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-end"]');
    expect(onRequestEnd).toHaveBeenCalledTimes(1);
    expect(sheet()).toBeNull();
  });

  it("the End row of an ended terminal removes it, and is off while that is on its way", () => {
    extraProps = { onRequestEnd: vi.fn(), endRemove: true, endPending: true };
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    const row = host!.querySelector<HTMLButtonElement>('[data-testid="kb-term-end"]')!;
    expect(row.textContent).toBe("Remove");
    expect(row.disabled).toBe(true);
  });

  it("no End row without a host request, and no End button anywhere in the title bar", () => {
    mount(fakeTerm(false).term);
    expect(host!.querySelector('[data-testid="kb-term-phone-bar"] [data-testid="kb-term-end"]')).toBeNull();
    click('[data-testid="kb-term-phone-more"]');
    expect(host!.querySelector('[data-testid="kb-term-end"]')).toBeNull();
  });

  it("dock owners register their rows: Fit, Release, Commands and Edit quick replies appear once they exist", () => {
    const fit = vi.fn();
    const release = vi.fn();
    const commands = vi.fn();
    const replies = vi.fn();
    extraProps = {
      renderDrive: () => createElement(Registrar, { fit, release, commands, replies }),
    };
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-more"]');
    for (const id of ["kb-term-more-fit", "kb-term-more-release", "kb-term-more-commands", "kb-term-more-replies"]) {
      expect(host!.querySelector(`[data-testid="${id}"]`), id).not.toBeNull();
    }
    click('[data-testid="kb-term-more-fit"]');
    expect(fit).toHaveBeenCalledTimes(1);
    expect(sheet()).toBeNull();
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-commands"]');
    expect(commands).toHaveBeenCalledTimes(1);
  });

  it("Commands from Read mode goes to the terminal first: its sheet stands over the dock, which Read hides", () => {
    const commands = vi.fn();
    extraProps = { renderDrive: () => createElement(Registrar, { fit: vi.fn(), release: vi.fn(), commands, replies: vi.fn() }) };
    mount(fakeTerm(false).term);
    click('[data-testid="kb-term-phone-mode"]');
    expect(host!.querySelector('[data-testid="kb-term-read-text"]')).not.toBeNull();
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-commands"]');
    expect(host!.querySelector('[data-testid="kb-term-read-text"]')).toBeNull();
    expect(commands).toHaveBeenCalledTimes(1);
  });
});

describe("QUOTE: from Read the screen comes first, then the quote goes on its prompt", () => {
  it.each(["claude", "omp"])("%s", async (harness) => {
    const rig = rigFetch();
    const end = tellQuotePlace("abcd1234", { rowHasText: () => false, brackets: () => true });
    try {
      host = document.createElement("div");
      document.body.appendChild(host);
      root = createRoot(host);
      const hostRef = { current: null as HTMLDivElement | null };
      const { term } = fakeTerm(false);
      act(() =>
        root!.render(
          createElement(
            QueryClientProvider,
            { client: new QueryClient() },
            createElement(TermRailContext.Provider, { value: { termId: "abcd1234", harness } }, createElement(Harness, { term, hostRef })),
          ),
        ),
      );
      const text = (): HTMLElement | null => host!.querySelector('[data-testid="kb-term-read-text"]');
      click('[data-testid="kb-term-phone-mode"]');
      await act(async () => {
        document.getSelection()!.setBaseAndExtent(text()!.firstChild!, 0, text()!.firstChild!, 5);
        document.dispatchEvent(new Event("selectionchange"));
        await new Promise((r) => setTimeout(r, 100));
      });
      click('[data-testid="kb-quote"]');
      expect(text()).toBeNull();
      expect(document.getSelection()!.isCollapsed).toBe(true);
      await vi.waitFor(() => expect(rig.calls.filter((c) => c.url.endsWith("/paste")).map((c) => c.json?.text)).toEqual(['"alpha" ']));
    } finally {
      end();
      vi.unstubAllGlobals();
    }
  });
});

function Registrar(p: { fit: () => void; release: () => void; commands: () => void; replies: () => void }) {
  useRegisterGridActions(p.fit, p.release, false);
  useRegisterMoreAction("commands", p.commands);
  useRegisterMoreAction("replies", p.replies);
  return null;
}
