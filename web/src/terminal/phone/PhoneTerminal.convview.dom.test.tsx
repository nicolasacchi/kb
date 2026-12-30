// @vitest-environment jsdom
// The Conversation view on the phone: it opens by the title bar's icon and by nothing else, closes by its own
// Close button, the icon, Back and Read mode, and gives way to the prompt or a question without closing.
// jsdom has no layout: the rects are set by hand; real boxes are the phone e2e's job.

import { act, createElement, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { FakeTerm } from "../convview/fakeTerm.testkit";
import { rememberReader } from "../convview/readerMemory";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { toast } from "../../lib/toast";
import {
  PHONE_CONV_ALT_TEXT,
  PHONE_CONV_BAR_PX,
  PHONE_CONV_KB_MIN_PX,
  PHONE_CONV_KEYBOARD_TEXT,
  PHONE_CONV_MIN_PX,
  PHONE_CONV_NO_CAPTURE_TEXT,
  PHONE_CONV_NO_ROOM_TEXT,
  PHONE_CONV_QUESTION_TEXT,
  PHONE_CONV_READ_FAILED_TEXT,
  phoneConvBox,
} from "./usePhoneConvView";
import { resetKeyboardBaselineForTests } from "./keyboardOpen";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { useDirectInput } from "./directInput";
import { usePhoneFind } from "./phoneFind";
import { attachAltState, type AltTerm } from "../altState";
import { findScreenNote, readScreenNote } from "../harnessCaps";

const conv = vi.hoisted(() => ({
  data: undefined as unknown,
  live: [] as unknown[],
  error: false,
  refetch: (() => Promise.resolve({})) as () => Promise<unknown>,
  reads: 0,
}));

vi.mock("../../components/ConfirmProvider", async (orig) => ({
  ...(await orig<typeof import("../../components/ConfirmProvider")>()),
  useConfirm: () => async () => true,
}));
vi.mock("../../hooks/useConversation", () => ({
  useConversation: () => {
    conv.reads += 1;
    return { data: conv.data, isError: conv.error, refetch: conv.refetch };
  },
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: conv.live, loading: false }) }));
vi.mock("../convview/ConvView", async () => {
  const React = await import("react");
  const { ConvRunContext } = await import("../convview/ConvRun");
  return {
    ConvView: (p: { sid: string; height: number; collapsed?: string | null; onClose: () => void }) =>
      React.createElement(
        "div",
        { "data-testid": "convview", "data-height": p.height, "data-sid": p.sid, "data-run": React.useContext(ConvRunContext)?.state },
        React.createElement("button", { "data-testid": "convview-close", onClick: p.onClose }, "Close"),
        p.collapsed ? React.createElement("span", { "data-testid": "convview-collapsed" }, p.collapsed) : null,
      ),
  };
});

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ROWS = 30;
const CELL = 17;
const SCREEN_H = ROWS * CELL; // 510
const OK_GEN = "1000-5";

const geom = { screenTop: 0, screenH: SCREEN_H, watchTop: 0, watchH: 600 };

function rect(top: number, height: number): DOMRect {
  return { top, height, bottom: top + height, left: 0, right: 390, width: 390, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
}

class PhoneFake extends FakeTerm {
  cols = 120;
  textarea = document.createElement("textarea");
  options = { fontSize: 12, disableStdin: false, scrollback: 20000 };
  private readonly resizeListeners = new Set<() => void>();
  constructor() {
    const el = document.createElement("div");
    el.className = "xterm";
    const screen = document.createElement("div");
    screen.className = "xterm-screen";
    // As in a browser, the rect includes the move of the element the terminal stands in.
    screen.getBoundingClientRect = () => {
      const moved = screen.closest<HTMLElement>(".kb-term-phone__wrap")?.style.transform ?? "";
      return rect(geom.screenTop + Number(/translateY\((-?\d+)px\)/.exec(moved)?.[1] ?? 0), geom.screenH);
    };
    el.appendChild(screen);
    super(ROWS, 100, el);
    this.promptBox(1);
  }
  get normal(): { length: number; getLine: () => { translateToString: () => string } } {
    return { length: 1, getLine: () => ({ translateToString: () => "x" }) };
  }
  onResize(cb: () => void): { dispose(): void } {
    this.resizeListeners.add(cb);
    return { dispose: () => void this.resizeListeners.delete(cb) };
  }
  fireResize(): void {
    for (const l of [...this.resizeListeners]) l();
  }
  private readonly cursorListeners = new Set<() => void>();
  onCursorMove(cb: () => void): { dispose(): void } {
    this.cursorListeners.add(cb);
    return { dispose: () => void this.cursorListeners.delete(cb) };
  }
  /** Output / a prompt-box redraw: the cursor moved. */
  fireCursor(): void {
    for (const l of [...this.cursorListeners]) l();
  }
  private readonly writeListeners = new Set<() => void>();
  onWriteParsed(cb: () => void): { dispose(): void } {
    this.writeListeners.add(cb);
    return { dispose: () => void this.writeListeners.delete(cb) };
  }
  /** The program wrote to the screen. */
  fireWrite(): void {
    for (const l of [...this.writeListeners]) l();
  }
}

/** The phone view reads `buffer.normal` (Read mode) beside the active buffer. */
function withNormal(t: PhoneFake): PhoneTerm {
  const base = Object.getOwnPropertyDescriptor(FakeTerm.prototype, "buffer")!.get!;
  Object.defineProperty(t, "buffer", {
    get() {
      return { active: base.call(t).active, normal: t.normal };
    },
  });
  return t as unknown as PhoneTerm;
}

let root: Root | null = null;
let host: HTMLElement | null = null;
let term: PhoneFake;
let termView: PhoneTerm;
let sheetClosed = 0;
let rerender: () => void = () => {};

interface MountOpts {
  harness?: string;
  renderer?: "fullscreen";
  sid?: string | undefined;
  drive?: () => ReactElement;
  sendInput?: (d: string) => boolean;
  openPanels?: (opener: HTMLElement | null) => void;
}

function SheetLike(p: { children: ReactElement }): ReactElement {
  // The Sheet registers its close request before anything inside it.
  useCloseRequest(true, () => {
    sheetClosed += 1;
  });
  return p.children;
}

function Harness(p: { o: MountOpts; hostRef: { current: HTMLDivElement | null } }): ReactElement {
  const [mode, setMode] = useState<PhoneMode>("watch");
  const [, setTick] = useState(0);
  rerender = () => setTick((n) => n + 1);
  const rail: TermRailContextValue = {
    termId: "t1",
    harness: p.o.harness ?? "claude",
    ...("sid" in p.o ? (p.o.sid === undefined ? {} : { sid: p.o.sid }) : { sid: "s1" }),
    ...(p.o.openPanels ? { openPanels: p.o.openPanels } : {}),
  };
  return createElement(
    TermRailContext.Provider,
    { value: rail },
    createElement(
      SheetLike,
      null,
      createElement(PhoneTerminal, {
        term: termView,
        profile: { cols: 120, rows: ROWS },
        hostRef: p.hostRef,
        mode,
        onMode: setMode,
        stream: { phase: "live", applied: 1, resets: 0, gaps: 0 },
        caption: "live",
        ...(p.o.renderer ? { renderer: p.o.renderer } : {}),
        ...(p.o.sendInput ? { sendInput: p.o.sendInput } : {}),
        ...(p.o.drive ? { renderDrive: p.o.drive } : {}),
      }),
    ),
  );
}

function mount(o: MountOpts = {}): void {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const hostRef = { current: null as HTMLDivElement | null };
  act(() => root!.render(createElement(Harness, { o, hostRef })));
  q(".kb-term-phone__watch").getBoundingClientRect = () => rect(geom.watchTop, geom.watchH);
}

class FakeCloseWatcher {
  static all: FakeCloseWatcher[] = [];
  live = true;
  oncancel: ((e: Event) => void) | null = null;
  onclose: ((e: Event) => void) | null = null;
  constructor() {
    FakeCloseWatcher.all.push(this);
  }
  requestClose(): void {
    this.close();
  }
  close(): void {
    if (!this.live) return;
    this.onclose?.(new Event("close"));
    this.live = false;
  }
  destroy(): void {
    this.live = false;
  }
  /** Android Back: the most recently created live watcher closes (Chrome's stack). */
  static back(): void {
    const w = [...FakeCloseWatcher.all].reverse().find((x) => x.live);
    act(() => w?.requestClose());
  }
  static liveCount(): number {
    return FakeCloseWatcher.all.filter((w) => w.live).length;
  }
}

const q = (sel: string): HTMLElement => host!.querySelector(sel) as HTMLElement;
const has = (sel: string): boolean => host!.querySelector(sel) !== null;
const VIEW = ".kb-term-phone__conv";
const ICON = '[data-testid="kb-term-phone-conv-btn"]';
const click = (sel: string): void => act(() => q(sel).click());
const pressed = (): string | null => q(ICON).getAttribute("aria-pressed");
const collapsed = (): string | null => host!.querySelector('[data-testid="convview-collapsed"]')?.textContent ?? null;

function ptr(type: string, id: number, x: number, y: number, target?: Element): void {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, {
    pointerId: { value: id },
    clientX: { value: x },
    clientY: { value: y },
    pointerType: { value: "touch" },
  });
  act(() => {
    (target ?? q("[data-kb-term-viewport]")).dispatchEvent(ev);
  });
}

/** A finger drag DOWN the terminal (the history scrolls up) of `px` pixels. */
function dragDown(px = 300, id = 1): void {
  ptr("pointerdown", id, 100, 100);
  ptr("pointermove", id, 100, 110);
  for (let y = 120; y <= 100 + px; y += 10) ptr("pointermove", id, 100, y);
  ptr("pointerup", id, 100, 100 + px);
}

async function settle(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
  });
}

function liveRow(over: Partial<LiveStatusRow>): LiveStatusRow {
  return { session_id: "s1", holder: "agent", blocked: false, since_unix: 0, ...over } as LiveStatusRow;
}

/** CVTYPE: model the soft keyboard (a shorter visual viewport + a focused editable). jsdom has neither. */
function setViewport(h: number, scale = 1): void {
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 844 });
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: { height: h, scale, addEventListener: () => {}, removeEventListener: () => {} },
  });
}
function focusEditable(): void {
  const ta = document.createElement("textarea");
  document.body.appendChild(ta);
  ta.focus();
}

beforeEach(() => {
  vi.spyOn(toast, "info").mockImplementation(() => undefined as never);
  resetKeyboardBaselineForTests();
  setViewport(844);
  window.localStorage.clear();
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
  conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
  conv.live = [];
  conv.error = false;
  conv.refetch = vi.fn(() => Promise.resolve({ data: conv.data, isError: conv.error }));
  conv.reads = 0;
  sheetClosed = 0;
  rememberReader("t1", false);
  Object.assign(geom, { screenTop: 0, screenH: SCREEN_H, watchTop: 0, watchH: 600 });
  FakeCloseWatcher.all = [];
  (window as unknown as { CloseWatcher?: unknown }).CloseWatcher = FakeCloseWatcher;
  term = new PhoneFake();
  termView = withNormal(term);
});

afterEach(() => {
  delete (window as unknown as { visualViewport?: unknown }).visualViewport;
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 768 });
  resetPhoneDirectPrefForTest();
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
  window.localStorage.clear();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

/** Frames run when the test says so (a coasting fling must not recurse through a sync mock). */
async function manualFrames(): Promise<() => void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 60));
  });
  const queued: FrameRequestCallback[] = [];
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => queued.push(cb));
  return () => {
    act(() => {
      for (const cb of queued.splice(0)) cb(0);
    });
  };
}

async function opened(o: MountOpts = {}): Promise<void> {
  mount(o);
  click(ICON);
  await settle();
  expect(has(VIEW)).toBe(true);
}

describe("phoneConvBox", () => {
  const base = { rows: ROWS, liveRow: 23, minViewPx: PHONE_CONV_MIN_PX };
  it("runs from the watch top down to the first live row, whether the grid is taller or shorter than the watch", () => {
    expect(phoneConvBox({ ...base, watch: { top: 0, height: 600 }, screen: { top: 60, height: SCREEN_H } })).toEqual({ shape: "view", room: 451 });
    expect(phoneConvBox({ ...base, watch: { top: 0, height: 400 }, screen: { top: -110, height: SCREEN_H } })).toEqual({ shape: "view", room: 281 });
  });
  it("too little room for the view leaves its bar, too little for the bar leaves nothing", () => {
    const at = (h: number) => phoneConvBox({ ...base, watch: { top: 0, height: h }, screen: { top: h - SCREEN_H, height: SCREEN_H } }).shape;
    const floor = 7 * CELL;
    expect(at(floor + PHONE_CONV_MIN_PX)).toBe("view");
    expect(at(floor + PHONE_CONV_MIN_PX - 1)).toBe("bar");
    expect(at(floor + PHONE_CONV_BAR_PX)).toBe("bar");
    expect(at(floor + PHONE_CONV_BAR_PX - 1)).toBe("none");
  });
});

describe("the panels from the More sheet", () => {
  const MORE_BTN = '[data-testid="kb-term-phone-more"]';
  const PANELS = '[data-testid="kb-term-more-panels"]';
  const SHEET = '[data-testid="kb-term-more-sheet"]';

  it("over the open view: More closes, the shell is asked once with the More button as the opener, and the view stays", async () => {
    const openPanels = vi.fn();
    await opened({ openPanels });
    click(MORE_BTN);
    click(PANELS);
    expect(openPanels.mock.calls).toEqual([[q(MORE_BTN)]]);
    expect(has(SHEET)).toBe(false);
    expect(has(VIEW)).toBe(true);
  });

  it("the soft keyboard stays as it was: a focused proxy keeps the focus, an unfocused one is not given it", () => {
    setPhoneDirectPref(true);
    mount({ openPanels: vi.fn(), sendInput: () => true });
    const proxy = q("[data-kb-term-input]");
    act(() => proxy.focus());
    click(MORE_BTN);
    click(PANELS);
    expect(document.activeElement).toBe(proxy);
    act(() => proxy.blur());
    click(MORE_BTN);
    click(PANELS);
    expect(has(SHEET)).toBe(false);
    expect(document.activeElement).not.toBe(proxy);
  });

  it("in full screen, which is the whole page's, they are offered as ever: row and guide entry", async () => {
    let fsEl: Element | null = null;
    const full = "kb-term-phone-fullscreen";
    const proto = HTMLElement.prototype as unknown as Record<string, unknown>;
    Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
    Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => fsEl });
    proto.requestFullscreen = async function (this: Element): Promise<void> {
      fsEl = this;
      document.dispatchEvent(new Event("fullscreenchange"));
    };
    try {
      mount({ openPanels: vi.fn() });
      click(MORE_BTN);
      await act(async () => q(`[data-testid="${full}"]`).click());
      expect(fsEl).toBe(document.documentElement);
      click(MORE_BTN);
      expect(q(`[data-testid="${full}"]`).textContent).toBe("Exit full screen");
      expect(has(PANELS)).toBe(true);
      click('[data-testid="kb-term-more-guide"]');
      const names = [...q('[data-testid="kb-term-icon-guide"]').querySelectorAll(".kb-term-more__guide-row .kb-term-more__label")].map((e) => e.textContent);
      expect(names).toContain("Panels");
      act(() => {
        fsEl = null;
        document.dispatchEvent(new Event("fullscreenchange"));
      });
    } finally {
      delete proto.requestFullscreen;
      for (const k of ["fullscreenElement", "fullscreenEnabled"]) Reflect.deleteProperty(document, k);
    }
  });

  it("no shell around the terminal: no row", () => {
    mount();
    click(MORE_BTN);
    expect(has(PANELS)).toBe(false);
  });
});

describe("opening", () => {
  it("a drag of any length, and the fling after it, scrolls the terminal's own history and opens nothing", async () => {
    mount();
    dragDown(600);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 80));
    });
    expect(term.viewportY).toBeLessThan(term.baseY);
    expect(has(VIEW)).toBe(false);
    expect(pressed()).toBe("false");
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("the icon opens it over the watch, outside the panning wrap, with the terminal back at its bottom", async () => {
    mount();
    act(() => term.scrollLines(-20));
    click(ICON);
    await settle();
    expect(pressed()).toBe("true");
    const v = q(VIEW);
    expect(v.parentElement).toBe(q(".kb-term-phone__watch"));
    expect(q(".kb-term-phone__wrap").contains(v)).toBe(false);
    // 30 rows, a one-line prompt box: 7 live rows (119 px) stay visible under it.
    expect(v.style.height).toBe("391px");
    expect(term.viewportY).toBe(term.baseY);
  });

  it.each([
    ["claude", {}],
    ["omp", { harness: "omp" }],
    ["a full-screen omp", { harness: "omp", renderer: "fullscreen" }],
  ] as Array<[string, MountOpts]>)("%s with a session: the slot is Conversation and Read mode is a More row", (_n, o) => {
    mount(o);
    expect(has(ICON)).toBe(true);
    expect(has('[data-testid="kb-term-phone-mode"]')).toBe(false);
    expect(conv.reads).toBeGreaterThan(0);
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-read"]');
    expect(has('[data-testid="kb-term-read"]')).toBe(true);
    expect(has('[data-testid="kb-term-more-sheet"]')).toBe(false);
  });

  it.each([
    ["another harness", { harness: "codex" }],
    ["no bound session", { sid: undefined }],
    ["a full-screen Claude", { renderer: "fullscreen" }],
  ] as Array<[string, MountOpts]>)("%s: the slot is Read mode, there is no such row, and nothing is read", (_n, o) => {
    mount(o);
    expect(has(ICON)).toBe(false);
    expect(has('[data-testid="kb-term-phone-mode"]')).toBe(true);
    expect(conv.reads).toBe(0);
    click('[data-testid="kb-term-phone-more"]');
    expect(has('[data-testid="kb-term-more-read"]')).toBe(false);
  });

  describe("before there is something to read", () => {
    /** A read that answers when the test says so. */
    function heldRead(): (data: unknown, error?: boolean) => Promise<void> {
      let answer: (r: unknown) => void = () => {};
      conv.refetch = vi.fn(() => new Promise((r) => (answer = r)));
      return async (data, error = false) => {
        conv.data = data;
        conv.error = error;
        await act(async () => {
          rerender();
          answer({ data, isError: error });
          await Promise.resolve();
        });
      };
    }
    const OK = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };

    it("a press while the read is out opens it when the read answers, however often it was pressed", async () => {
      conv.data = undefined;
      const answer = heldRead();
      mount();
      click(ICON);
      click(ICON);
      expect(has(VIEW)).toBe(false);
      expect(conv.refetch).toHaveBeenCalledTimes(1);
      await answer(OK);
      expect(has(VIEW)).toBe(true);
      expect(toast.info).not.toHaveBeenCalled();
    });

    it.each([
      ["no capture yet", { kind: "none" }, false, PHONE_CONV_NO_CAPTURE_TEXT],
      ["a failed read", undefined, true, PHONE_CONV_READ_FAILED_TEXT],
    ] as Array<[string, unknown, boolean, string]>)("%s: each press asks again and says so once", async (_n, data, error, text) => {
      conv.data = data;
      conv.error = error;
      const answer = heldRead();
      mount();
      click(ICON);
      expect(conv.refetch).toHaveBeenCalledTimes(1);
      await answer(data, error);
      expect(has(VIEW)).toBe(false);
      expect(vi.mocked(toast.info).mock.calls).toEqual([[text]]);
      click(ICON);
      expect(conv.refetch).toHaveBeenCalledTimes(2);
      await answer(OK);
      expect(has(VIEW)).toBe(true);
    });

    it("going to Read mode takes the press back", async () => {
      conv.data = undefined;
      const answer = heldRead();
      mount();
      click(ICON);
      click('[data-testid="kb-term-phone-more"]');
      click('[data-testid="kb-term-more-read"]');
      await answer({ kind: "none" });
      expect(toast.info).not.toHaveBeenCalled();
      click('[data-testid="kb-term-read-watch"]');
      expect(has(VIEW)).toBe(false);
    });
  });
});

describe("closing", () => {
  it.each([
    ["its Close button", '[data-testid="convview-close"]'],
    ["the icon again", ICON],
  ])("%s closes it and the icon opens it again", async (_n, sel) => {
    await opened();
    click(sel);
    expect(has(VIEW)).toBe(false);
    expect(pressed()).toBe("false");
    click(ICON);
    expect(has(VIEW)).toBe(true);
  });

  it("Back closes the view first and the Sheet second", async () => {
    await opened();
    FakeCloseWatcher.back();
    expect(has(VIEW)).toBe(false);
    expect(sheetClosed).toBe(0);
    FakeCloseWatcher.back();
    expect(sheetClosed).toBe(1);
  });

  it("Read mode closes it, and coming back to the terminal does not open it", async () => {
    await opened();
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-read"]');
    expect(has(VIEW)).toBe(false);
    click('[data-testid="kb-term-read-watch"]');
    expect(has(VIEW)).toBe(false);
  });

  it("the icon in Read mode goes to the terminal and opens it", async () => {
    mount();
    click('[data-testid="kb-term-phone-more"]');
    click('[data-testid="kb-term-more-read"]');
    click(ICON);
    await settle();
    expect(has('[data-testid="kb-term-read"]')).toBe(false);
    expect(has(VIEW)).toBe(true);
  });

  it("typing, Enter and an answer from the dock leave it open", async () => {
    setPhoneDirectPref(true);
    const typed = vi.fn();
    function Dock(p: { onTyped?: () => void }): ReactElement {
      const d = useDirectInput();
      return createElement(
        "div",
        null,
        createElement("button", { "data-testid": "k-enter", onClick: () => void d?.send("ls\r") }),
        createElement("button", { "data-testid": "k-answer", onClick: () => p.onTyped?.() }),
      );
    }
    const send = vi.fn(() => true);
    await opened({ sendInput: send, drive: () => createElement(Dock, { onTyped: typed }) });
    click('[data-testid="k-enter"]');
    click('[data-testid="k-answer"]');
    expect(send).toHaveBeenCalledWith("ls\r");
    expect(typed).toHaveBeenCalledTimes(1);
    expect(has(VIEW)).toBe(true);
  });

  it("a lost binding leaves it open on the session it reads, offers no Run there, and gives the slot back once closed", async () => {
    conv.live = [liveRow({ holder: "human", state: "waiting" })];
    const o: MountOpts = { sid: "s1" };
    await opened(o);
    const node = q('[data-testid="convview"]');
    expect(node.dataset.run).toBe("ready");
    o.sid = undefined;
    act(() => rerender());
    await settle();
    expect(q('[data-testid="convview"]')).toBe(node);
    expect(node.dataset.sid).toBe("s1");
    expect(node.dataset.run).toBe("unknown");
    expect(pressed()).toBe("true");
    // The binding comes back, with another session: the same view reads that one.
    o.sid = "s2";
    act(() => rerender());
    expect(q('[data-testid="convview"]')).toBe(node);
    expect(node.dataset.sid).toBe("s2");
    o.sid = undefined;
    act(() => rerender());
    click(ICON);
    expect(has(VIEW)).toBe(false);
    expect(has(ICON)).toBe(false);
    expect(has('[data-testid="kb-term-phone-mode"]')).toBe(true);
  });

  it("a terminal left with its view open comes back with it, and Back still closes the view before the Sheet", async () => {
    await opened();
    act(() => root!.unmount());
    host!.remove();
    FakeCloseWatcher.all = [];
    mount();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 60));
    });
    expect(has(VIEW)).toBe(true);
    FakeCloseWatcher.back();
    expect(has(VIEW)).toBe(false);
    expect(sheetClosed).toBe(0);
    act(() => root!.unmount());
    host!.remove();
    mount();
    await settle();
    expect(has(VIEW)).toBe(false);
  });
});

describe("the prompt always has its room", () => {
  // A one-line prompt box: 7 live rows.
  const FLOOR_PX = 7 * CELL;
  /** Watch height `h`, the grid at its bottom (its top rows clipped). */
  function watchOf(h: number): void {
    geom.watchH = h;
    geom.screenTop = h - SCREEN_H;
  }
  const height = (): string => q(VIEW).style.height;

  it("shrinks with the watch, collapses to its bar, goes out of sight, and comes back whole: the same view all along", async () => {
    await opened();
    const frame = await manualFrames();
    const node = q('[data-testid="convview"]');
    const at = (h: number): void => {
      watchOf(h);
      act(() => term.fireResize());
      frame();
    };
    at(FLOOR_PX + 181);
    expect(height()).toBe("181px");
    at(FLOOR_PX + 100);
    expect(q(VIEW).dataset.shape).toBe("bar");
    expect(height()).toBe(`${PHONE_CONV_BAR_PX}px`);
    expect(collapsed()).toBe(PHONE_CONV_NO_ROOM_TEXT);
    // The list keeps the height it had, so it is not re-laid out for the bar.
    expect(node.dataset.height).toBe("181");
    at(FLOOR_PX + 10);
    expect(q(VIEW).dataset.shape).toBe("none");
    expect(pressed()).toBe("true");
    at(600);
    expect(height()).toBe("481px");
    expect(collapsed()).toBeNull();
    expect(q('[data-testid="convview"]')).toBe(node);
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("with the keyboard up a smaller view is still worth showing; under that the bar says it is the keyboard", async () => {
    await opened();
    const frame = await manualFrames();
    setViewport(400);
    focusEditable();
    watchOf(FLOOR_PX + PHONE_CONV_KB_MIN_PX);
    act(() => term.fireResize());
    frame();
    expect(q(VIEW).dataset.shape).toBe("view");
    watchOf(FLOOR_PX + PHONE_CONV_KB_MIN_PX - 1);
    act(() => term.fireResize());
    frame();
    expect(collapsed()).toBe(PHONE_CONV_KEYBOARD_TEXT);
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("the panel ends at the keyboard, not under it: the sheet's handle above it is taken off its height", () => {
    vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockReturnValue(13);
    setViewport(400);
    mount();
    expect(q("[data-kb-term-root]").style.getPropertyValue("--kb-term-vvh")).toBe("387px");
  });

  it("follows the prompt box growing a line, and the grid being lifted by the cursor follow", async () => {
    await opened();
    const frame = await manualFrames();
    term.promptBox(3);
    act(() => term.fireWrite());
    frame();
    expect(height()).toBe(`${391 - CELL}px`);
    geom.screenTop = -34;
    await act(async () => {
      q(".kb-term-phone__wrap").style.marginBottom = "34px";
      await Promise.resolve();
    });
    frame();
    expect(height()).toBe(`${391 - CELL - 34}px`);
  });

  it("a prompt with the cursor parked above it (a spinner line) is still found", async () => {
    term.cursorY = 18;
    await opened();
    expect(height()).toBe("391px");
  });

  it("a permission question taller than half the screen stays whole, and the view stays open", async () => {
    await opened();
    const frame = await manualFrames();
    const line = (r: number, text: string): void => void term.lines.set(term.baseY + r, text);
    // An asked question: a rule, the text, its choices, a second rule, one more choice, the key hints.
    line(9, "\u2500".repeat(60));
    line(10, " Which way?");
    for (let r = 11; r < 20; r += 1) line(r, ` why this matters, line ${r - 10}`);
    line(20, " \u276f 1. The short one");
    line(21, "   2. The long one");
    line(22, "\u2500".repeat(60));
    line(23, "   3. Talk about it first");
    for (let r = 24; r < ROWS; r += 1) line(r, "");
    line(25, " Enter to select, Esc to cancel");
    term.cursorY = 24;
    conv.live = [liveRow({ blocked: true })];
    act(() => rerender());
    act(() => term.fireWrite());
    frame();
    expect(height()).toBe(`${9 * CELL}px`);
    watchOf(SCREEN_H - 60);
    act(() => term.fireWrite());
    frame();
    expect(collapsed()).toBe(PHONE_CONV_QUESTION_TEXT);
    expect(pressed()).toBe("true");
  });

  describe("empty rows under a prompt that stands high", () => {
    const wrap = (): HTMLElement => q(".kb-term-phone__wrap");
    /** A young session: its prompt box `blank` rows above the bottom, nothing under it. */
    function high(blank: number): void {
      const top = ROWS - blank - 5;
      for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, r < top ? `line ${r}` : "");
      term.lines.set(term.baseY + top, "\u2500".repeat(60));
      term.lines.set(term.baseY + top + 1, "> ");
      term.lines.set(term.baseY + top + 2, "\u2500".repeat(60));
      term.lines.set(term.baseY + top + 4, "  status");
      term.cursorY = top + 1;
    }

    it("the terminal is moved down by them, the view takes the room, and closing puts it back", async () => {
      high(12);
      await opened();
      expect(wrap().style.transform).toBe(`translateY(${12 * CELL}px)`);
      // Five live rows under the view, whatever the row they stand on.
      expect(height()).toBe(`${SCREEN_H - 5 * CELL}px`);
      click(ICON);
      expect(wrap().style.transform).toBe("");
    });

    it("rows that fill are followed in the same frame; rows that empty only when they stay empty", async () => {
      high(12);
      await opened();
      const frame = await manualFrames();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        high(4);
        act(() => term.fireWrite());
        frame();
        expect(wrap().style.transform).toBe(`translateY(${4 * CELL}px)`);
        // A repaint in two writes: cleared, then drawn again.
        high(20);
        act(() => term.fireWrite());
        frame();
        high(4);
        act(() => term.fireWrite());
        frame();
        act(() => void vi.advanceTimersByTime(1000));
        expect(wrap().style.transform).toBe(`translateY(${4 * CELL}px)`);
        high(20);
        act(() => term.fireWrite());
        frame();
        expect(wrap().style.transform).toBe(`translateY(${4 * CELL}px)`);
        act(() => void vi.advanceTimersByTime(1000));
        expect(wrap().style.transform).toBe(`translateY(${20 * CELL}px)`);
      } finally {
        vi.useRealTimers();
      }
    });

    it("a grid the cursor follow has lowered already goes down only by what is left", async () => {
      high(12);
      // The follow holds the grid 5 rows down.
      geom.screenTop = 600 - SCREEN_H + 5 * CELL;
      await opened();
      expect(wrap().style.transform).toBe(`translateY(${7 * CELL}px)`);
    });

    it("collapsed, the terminal stands where it always does", async () => {
      high(12);
      watchOf(5 * CELL + 60);
      await opened();
      expect(q(VIEW).dataset.shape).not.toBe("view");
      expect(wrap().style.transform).toBe("");
    });
  });

  it("a full-screen program collapses it, and leaving the program brings it back", async () => {
    await opened();
    const frame = await manualFrames();
    term.type = "alternate";
    act(() => term.fireWrite());
    frame();
    expect(collapsed()).toBe(PHONE_CONV_ALT_TEXT);
    term.type = "normal";
    act(() => term.fireWrite());
    frame();
    expect(height()).toBe("391px");
  });

  it("a full-screen omp is on the alternate screen itself: the view stays whole over its prompt", async () => {
    term.type = "alternate";
    await opened({ harness: "omp", renderer: "fullscreen" });
    expect(collapsed()).toBeNull();
    expect(height()).toBe("391px");
  });

  it("Read and Find over a full-screen omp say where its history is; over another program Read says only that", () => {
    function FindButton(): ReactElement {
      const find = usePhoneFind();
      return createElement("button", { "data-testid": "probe-find", onClick: () => find?.open() }, "find");
    }
    const note = (): string | null => host!.querySelector('[data-testid="kb-term-phone-alt-note"]')?.textContent ?? null;
    const read = (): void => {
      click('[data-testid="kb-term-phone-more"]');
      click('[data-testid="kb-term-more-read"]');
      expect(has('[data-testid="kb-term-read"]')).toBe(false);
    };
    attachAltState(term as unknown as AltTerm);
    term.type = "alternate";
    mount({ harness: "omp", renderer: "fullscreen", drive: () => createElement(FindButton) });
    read();
    expect(note()).toBe(readScreenNote("omp"));
    click('[data-testid="probe-find"]');
    expect(note()).toBe(findScreenNote("omp"));
    act(() => root!.unmount());
    host!.remove();
    mount({ harness: "omp", drive: () => createElement(FindButton) });
    read();
    expect(note()).toBe("Read is unavailable in a full-screen program");
  });

  it("collapsed, the terminal's history scrolls; whole, the terminal stays at its bottom", async () => {
    await opened();
    const frame = await manualFrames();
    act(() => term.scrollLines(-5));
    await settle();
    expect(term.viewportY).toBe(term.baseY);
    watchOf(FLOOR_PX + 60);
    act(() => term.fireResize());
    frame();
    act(() => term.scrollLines(-5));
    await settle();
    expect(term.viewportY).toBe(term.baseY - 5);
    watchOf(600);
    act(() => term.fireResize());
    frame();
    await settle();
    expect(term.viewportY).toBe(term.baseY);
  });
});

describe("output while the operator reads the terminal's history never snaps it to the bottom", () => {
  /** Direct typing with the proxy focused, so the real cursor follow runs, and a drag up that has come to rest. */
  async function readingHistory(o: MountOpts): Promise<() => Promise<void>> {
    setPhoneDirectPref(true);
    function Dock(p: { onTyped?: () => void }): ReactElement {
      const d = useDirectInput();
      return createElement(
        "div",
        null,
        createElement("button", { "data-testid": "key", onClick: () => void d?.send("a") }),
        createElement("button", { "data-testid": "dock-send", onClick: () => p.onTyped?.() }),
      );
    }
    mount({ ...o, sendInput: () => true, drive: () => createElement(Dock, {}) });
    const frame = await manualFrames();
    act(() => q("[data-kb-term-input]").focus());
    frame();
    ptr("pointerdown", 1, 100, 100);
    for (let y = 110; y <= 400; y += 10) ptr("pointermove", 1, 100, y);
    // Resting before the finger lifts: no fling, so nothing extends the follow's quiet period.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 300));
    });
    ptr("pointerup", 1, 100, 400);
    expect(term.viewportY).toBeLessThan(term.baseY);
    const later = performance.now() + 3000;
    vi.spyOn(performance, "now").mockReturnValue(later);
    return async () => {
      act(() => {
        term.fireCursor();
        term.fireWrite();
      });
      frame();
      await settle();
    };
  }

  it.each([
    ["a terminal with a conversation", {}],
    ["another harness", { harness: "codex" }],
    ["a session that is not bound", { sid: undefined }],
  ] as Array<[string, MountOpts]>)("%s: it stays through output past the quiet period, until a key", async (_n, o) => {
    const output = await readingHistory(o);
    const at = term.viewportY;
    await output();
    expect(term.viewportY).toBe(at);
    click('[data-testid="key"]');
    await output();
    expect(term.viewportY).toBe(term.baseY);
  });

  it("a send from the dock ends it too", async () => {
    const output = await readingHistory({ harness: "codex" });
    click('[data-testid="dock-send"]');
    await output();
    expect(term.viewportY).toBe(term.baseY);
  });
});
