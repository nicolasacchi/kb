// @vitest-environment jsdom
// CVPHONE - the Conversation view on the phone: the manual drag arms the trigger (proxy off too),
// the view opens over the watch box, and every close path brings the live terminal back.
// jsdom has no layout: the rects are set by hand; real boxes are the phone e2e's job.

import { act, createElement, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { FakeTerm } from "../convview/fakeTerm.testkit";
import { prefs as convPrefs, resetPrefsSnapshotForTests } from "../convview/convViewPrefs";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { toast } from "../../lib/toast";
import {
  __resetPhoneConvHints,
  __setPhoneConvClock,
  PHONE_CONV_BLOCKED_TEXT,
  PHONE_CONV_HINT_COOLDOWN_MS,
  PHONE_CONV_KB_MIN_PX,
  PHONE_CONV_KB_NO_ROOM_TEXT,
  PHONE_CONV_NO_CAPTURE_TEXT,
  PHONE_CONV_NO_ROOM_TEXT,
  PHONE_CONV_READ_FAILED_TEXT,
  PHONE_CONV_REFETCH_COOLDOWN_MS,
  phoneConvBox,
} from "./usePhoneConvView";
import { CONV_COMPACT_MIN_PX } from "../convview/convState";
import { resetKeyboardBaselineForTests } from "./keyboardOpen";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { useDirectInput } from "./directInput";

const conv = vi.hoisted(() => ({
  data: undefined as unknown,
  live: [] as unknown[],
  error: false,
  fetching: false,
  refetch: (() => Promise.resolve()) as () => Promise<unknown>,
  reads: 0,
}));

vi.mock("../../components/ConfirmProvider", async (orig) => ({
  ...(await orig<typeof import("../../components/ConfirmProvider")>()),
  useConfirm: () => async () => true,
}));
vi.mock("../../hooks/useConversation", () => ({
  useConversation: () => {
    conv.reads += 1;
    return { data: conv.data, isError: conv.error, isFetching: conv.fetching, refetch: conv.refetch };
  },
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: conv.live, loading: false }) }));
const follow = vi.hoisted(() => ({ shouldSnap: undefined as undefined | (() => boolean) }));
vi.mock("./useCursorFollow", async (orig) => {
  const m = await orig<typeof import("./useCursorFollow")>();
  return {
    ...m,
    useCursorFollow: (o: Parameters<typeof m.useCursorFollow>[0]) => {
      follow.shouldSnap = o.shouldSnap;
      return m.useCursorFollow(o);
    },
  };
});
vi.mock("../convview/ConvView", async () => {
  const React = await import("react");
  return {
    ConvView: (p: { height: number; onClose: () => void; onRawScrollback: () => void }) =>
      React.createElement(
        "div",
        { "data-testid": "convview", style: { height: p.height } },
        React.createElement("button", { "data-testid": "convview-back", onClick: p.onClose }, "Back to live"),
        React.createElement("button", { "data-testid": "convview-raw-scrollback", onClick: p.onRawScrollback }, "Raw"),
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
    screen.getBoundingClientRect = () => rect(geom.screenTop, geom.screenH);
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
  sid?: string | undefined;
  drive?: () => ReactElement;
  sendInput?: (d: string) => boolean;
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
  __resetPhoneConvHints();
  resetKeyboardBaselineForTests();
  setViewport(844);
  window.localStorage.clear();
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
  resetPrefsSnapshotForTests();
  conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
  conv.live = [];
  conv.error = false;
  conv.fetching = false;
  conv.refetch = vi.fn(() => Promise.resolve());
  conv.reads = 0;
  sheetClosed = 0;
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
  resetPrefsSnapshotForTests();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe("phoneConvBox", () => {
  const base = { rows: ROWS, stripRows: 10, floorRows: 7 };
  it("a grid shorter than the watch: the view starts at the screen top and ends at the strip", () => {
    expect(phoneConvBox({ ...base, watch: { top: 0, height: 600 }, screen: { top: 60, height: SCREEN_H } })).toEqual({ top: 60, height: 340 });
  });
  it("a grid taller than the watch (screen top negative): the view spans from the watch top", () => {
    expect(phoneConvBox({ ...base, watch: { top: 0, height: 400 }, screen: { top: -100, height: SCREEN_H } })).toEqual({ top: 0, height: 240 });
  });
  it("never taller than the watch", () => {
    const b = phoneConvBox({ ...base, watch: { top: 0, height: 300 }, screen: { top: 0, height: SCREEN_H }, stripRows: 6, floorRows: 0 });
    expect(b!.height).toBeLessThanOrEqual(300);
  });
  it("container height minus the strip below the minimum: no view", () => {
    expect(phoneConvBox({ ...base, watch: { top: 0, height: 200 }, screen: { top: 0, height: SCREEN_H } })).toBeNull();
  });
});

describe("automatic open", () => {
  it("a drag with the proxy OFF arms the trigger and opens the view past K lines", async () => {
    mount();
    expect(has(VIEW)).toBe(false);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
    expect(q('[data-testid="convview"]')).not.toBeNull();
  });

  it("a manual drag stops the cursor follow snapping on a Claude terminal only (codex keeps PHIN1's follow)", async () => {
    mount({ harness: "codex" });
    dragDown();
    await settle();
    expect(follow.shouldSnap?.()).toBe(true);
    act(() => root!.unmount());
    host!.remove();
    mount();
    expect(follow.shouldSnap?.()).toBe(true);
    dragDown();
    await settle();
    expect(follow.shouldSnap?.()).toBe(false);
  });

  it("a short drag (< K lines) does not open", async () => {
    mount();
    dragDown(100);
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  it("a still tap never arms", async () => {
    mount();
    ptr("pointerdown", 1, 20, 20);
    ptr("pointerup", 1, 20, 20);
    act(() => term.scrollLines(-20));
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  it("the overlay is a child of the watch box, OUTSIDE the panning wrap, last in the box", async () => {
    mount();
    dragDown();
    await settle();
    const v = q(VIEW);
    expect(v.parentElement).toBe(q(".kb-term-phone__watch"));
    expect(q(".kb-term-phone__wrap").contains(v)).toBe(false);
    expect(q(".kb-term-phone__watch").lastElementChild).toBe(v);
    // 30 rows, a one-line prompt box: the strip is the floor alone, 7 rows (119 px), view = 510 - 119.
    expect(v.style.height).toBe("391px");
    expect(v.style.top).toBe("0px");
  });

  it("the first pin is deferred to a microtask (a scroll inside onScroll would be lost)", async () => {
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
    expect(term.scrollToBottomCalls).toBeGreaterThan(0);
    expect(term.viewportY).toBe(term.baseY);
  });

  it("a grid taller than the watch (screen top negative) opens over the intersection", async () => {
    geom.screenTop = -100;
    geom.watchH = 400;
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe("291px");
    expect(q(VIEW).style.top).toBe("0px");
  });

  it("no room for the minimum view above the strip: it does not open (raw scrolling)", async () => {
    geom.watchH = 200;
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  const NEVER: Array<{ name: string; o: MountOpts; setup: () => void }> = [
    { name: "a non-claude harness", o: { harness: "codex" }, setup: () => {} },
    { name: "a terminal with no bound session", o: { sid: undefined }, setup: () => {} },
    {
      name: "an ineligible capture",
      o: {},
      setup: () => {
        conv.data = { kind: "none" };
      },
    },
    {
      name: "a blocked session",
      o: {},
      setup: () => {
        conv.live = [liveRow({ blocked: true })];
      },
    },
    {
      name: "Raw terminal on for this terminal",
      o: {},
      setup: () => {
        convPrefs.setRaw("t1", true);
      },
    },
  ];
  it.each(NEVER)("never auto-opens for $name", async ({ o, setup }) => {
    setup();
    mount(o);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
  });
});

describe("close paths", () => {
  async function opened(o: MountOpts = {}): Promise<void> {
    mount(o);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
  }

  async function reopens(): Promise<boolean> {
    dragDown(300, 2);
    await settle();
    return has(VIEW);
  }

  it("Back to live closes, and a later drag opens it again", async () => {
    await opened();
    act(() => q('[data-testid="convview-back"]').click());
    expect(has(VIEW)).toBe(false);
    expect(await reopens()).toBe(true);
  });

  it("Android Back closes the view first and the Sheet second", async () => {
    await opened();
    expect(sheetClosed).toBe(0);
    FakeCloseWatcher.back();
    expect(has(VIEW)).toBe(false);
    expect(sheetClosed).toBe(0);
    FakeCloseWatcher.back();
    expect(sheetClosed).toBe(1);
  });

  it("a composer / key-bar SEND (the dock's onTyped(true)) closes", async () => {
    function Dock(p: { onTyped?: (submit?: boolean) => void }): ReactElement {
      return createElement("button", { "data-testid": "dock-typed", onClick: () => p.onTyped?.(true) });
    }
    await opened({ drive: () => createElement(Dock, {}) });
    act(() => q('[data-testid="dock-typed"]').click());
    expect(has(VIEW)).toBe(false);
    expect(await reopens()).toBe(true);
  });

  it("a direct input Enter closes (the shared send path), not term.onData", async () => {
    setPhoneDirectPref(true);
    function Dock(): ReactElement {
      const d = useDirectInput();
      return createElement("button", { "data-testid": "dock-direct", onClick: () => void d?.send("\r") });
    }
    const send = vi.fn(() => true);
    await opened({ sendInput: send, drive: () => createElement(Dock) });
    act(() => q('[data-testid="dock-direct"]').click());
    expect(send).toHaveBeenCalledWith("\r");
    expect(has(VIEW)).toBe(false);
  });

  it("a send that did not go out leaves the view open", async () => {
    setPhoneDirectPref(true);
    function Dock(): ReactElement {
      const d = useDirectInput();
      return createElement("button", { "data-testid": "dock-direct", onClick: () => void d?.send("\r") });
    }
    await opened({ sendInput: () => false, drive: () => createElement(Dock) });
    act(() => q('[data-testid="dock-direct"]').click());
    expect(has(VIEW)).toBe(true);
  });

  it("entering Read mode closes (and unmounts) the view", async () => {
    await opened();
    act(() => q('[data-testid="kb-term-phone-mode"]').click());
    expect(has(VIEW)).toBe(false);
    expect(q('[data-testid="kb-term-read"]')).not.toBeNull();
    // Back to Watch: the view stays closed until a new drag opens it.
    act(() => q('[data-testid="kb-term-read-watch"]').click());
    expect(has(VIEW)).toBe(false);
    expect(await reopens()).toBe(true);
  });

  it("a session turning blocked closes it", async () => {
    await opened();
    conv.live = [liveRow({ blocked: true })];
    act(() => rerender());
    expect(has(VIEW)).toBe(false);
  });

  it("Raw scrollback closes and holds auto-open off until the bottom is seen", async () => {
    await opened();
    act(() => term.scrollLines(-1)); // the pin has not run yet: leave the bottom so the peek is real
    act(() => q('[data-testid="convview-raw-scrollback"]').click());
    expect(has(VIEW)).toBe(false);
    expect(await reopens()).toBe(false);
  });

  it("the Android Back watcher exists only while the view is open", async () => {
    mount();
    expect(FakeCloseWatcher.liveCount()).toBe(1); // the Sheet's
    dragDown();
    await settle();
    expect(FakeCloseWatcher.liveCount()).toBe(2);
    act(() => q('[data-testid="convview-back"]').click());
    expect(FakeCloseWatcher.liveCount()).toBe(1);
  });
});

describe("while open", () => {
  it("a grid or watch resize re-clamps the height (the soft keyboard); too small closes", async () => {
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe("391px");
    // Let the open effect's own first frame run, so the next schedule is not coalesced into it.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 60));
    });
    // Frames run when the test says so (a coasting fling must not recurse through a sync mock).
    const queued: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => queued.push(cb));
    const frame = (): void => {
      act(() => {
        for (const cb of queued.splice(0)) cb(0);
      });
    };
    // The keyboard shrinks the watch; the bottom-anchored grid's top rows are clipped.
    geom.watchH = 300;
    geom.screenTop = -210;
    act(() => term.fireResize());
    frame();
    expect(q(VIEW).style.height).toBe("181px");
    // Too little left above the strip: the view closes, the live terminal is back.
    geom.watchH = 230;
    act(() => term.fireResize());
    frame();
    expect(has(VIEW)).toBe(false);
  });

  it("long press still enters Read mode", () => {
    vi.useFakeTimers();
    try {
      mount();
      ptr("pointerdown", 1, 100, 100);
      act(() => {
        vi.advanceTimersByTime(600);
      });
      expect(q('[data-testid="kb-term-read"]')).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

// ---------------------------------------------------------------------------------------------------------
// CVTYPE - the view stays open while the operator types and closes on SEND; it survives the soft keyboard.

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

describe("CVTYPE: typing keeps the view open, a send closes it", () => {
  async function openedWithDock(drive: () => ReactElement, sendInput?: (d: string) => boolean): Promise<void> {
    mount({ drive, ...(sendInput ? { sendInput } : {}) });
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
  }

  function DirectDock(): ReactElement {
    const d = useDirectInput();
    const btn = (id: string, bytes: string): ReactElement =>
      createElement("button", { key: id, "data-testid": id, onClick: () => void d?.send(bytes) });
    return createElement(
      "div",
      null,
      btn("k-abc", "abc"),
      btn("k-del", "\x7f"),
      btn("k-arrow", "\x1b[A"),
      btn("k-paste", "\x1b[200~one\ntwo\x1b[201~"),
      btn("k-enter", "\r"),
    );
  }

  it.each(["k-abc", "k-del", "k-arrow", "k-paste"])("direct typing (%s) reaches the terminal and keeps the view open", async (id) => {
    setPhoneDirectPref(true);
    const send = vi.fn(() => true);
    await openedWithDock(() => createElement(DirectDock), send);
    act(() => q(`[data-testid="${id}"]`).click());
    expect(send).toHaveBeenCalledTimes(1);
    expect(has(VIEW)).toBe(true);
  });

  it("a direct Enter closes the view after typing left it open", async () => {
    setPhoneDirectPref(true);
    const send = vi.fn(() => true);
    await openedWithDock(() => createElement(DirectDock), send);
    act(() => q('[data-testid="k-abc"]').click());
    expect(has(VIEW)).toBe(true);
    act(() => q('[data-testid="k-enter"]').click());
    expect(has(VIEW)).toBe(false);
  });

  it("the dock's onTyped() with no submit flag (typing, a quick reply that only pastes, Fit to phone) keeps it open; onTyped(true) closes", async () => {
    function Dock(p: { onTyped?: (submit?: boolean) => void }): ReactElement {
      return createElement(
        "div",
        null,
        createElement("button", { "data-testid": "dock-plain", onClick: () => p.onTyped?.() }),
        createElement("button", { "data-testid": "dock-submit", onClick: () => p.onTyped?.(true) }),
      );
    }
    await openedWithDock(() => createElement(Dock, {}));
    act(() => q('[data-testid="dock-plain"]').click());
    expect(has(VIEW)).toBe(true);
    act(() => q('[data-testid="dock-submit"]').click());
    expect(has(VIEW)).toBe(false);
  });

  it("the panel's own onTyped (the typing clock) still hears every call, with and without submit", async () => {
    const seen: Array<boolean | undefined> = [];
    function Dock(p: { onTyped?: (submit?: boolean) => void }): ReactElement {
      return createElement(
        "div",
        null,
        createElement("button", { "data-testid": "dock-plain", onClick: () => p.onTyped?.() }),
        createElement("button", { "data-testid": "dock-submit", onClick: () => p.onTyped?.(true) }),
      );
    }
    await openedWithDock(() => createElement(Dock, { onTyped: (submit?: boolean) => void seen.push(submit) } as never));
    act(() => q('[data-testid="dock-plain"]').click());
    act(() => q('[data-testid="dock-submit"]').click());
    expect(seen).toEqual([undefined, true]);
  });
});

describe("CVTYPE: the soft keyboard", () => {
  // 30 rows x 17 px, a one-line prompt box: rule row 23, floor 7 rows = 119 px.
  const FLOOR_PX = 7 * CELL;

  /** Watch height `h`, grid bottom-anchored (its top rows clipped). */
  function watchOf(h: number): void {
    geom.watchH = h;
    geom.screenTop = h - SCREEN_H;
  }
  function keyboardUp(): void {
    setViewport(400);
    focusEditable();
  }

  it("the reduced minimum is below the normal one and the numbers behind it hold", () => {
    expect(PHONE_CONV_KB_MIN_PX).toBe(CONV_COMPACT_MIN_PX);
    expect(PHONE_CONV_KB_MIN_PX).toBeLessThan(120);
  });

  it("phoneConvBox: an explicit minViewPx lowers the floor of the box; the default is unchanged", () => {
    const i = { watch: { top: 0, height: 219 }, screen: { top: -291, height: SCREEN_H }, rows: ROWS, stripRows: 7, floorRows: 7 };
    expect(phoneConvBox(i)).toBeNull();
    expect(phoneConvBox({ ...i, minViewPx: PHONE_CONV_KB_MIN_PX })).toEqual({ top: 0, height: 100 });
  });

  it("opening with the keyboard up: the normal minimum fails, the reduced one fits, the rule row stays visible and the typing row is uncovered", async () => {
    mount();
    watchOf(FLOOR_PX + 100);
    keyboardUp();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
    const top = parseFloat(q(VIEW).style.top);
    const h = parseFloat(q(VIEW).style.height);
    expect(h).toBe(100);
    const ruleRowTop = geom.screenTop + 23 * CELL;
    // The view ends at or above the prompt box's top rule (the rule row and everything below stay visible).
    expect(top + h).toBeLessThanOrEqual(ruleRowTop);
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("the same geometry with the keyboard DOWN does not open (byte-identical to before), and says so once", async () => {
    mount();
    watchOf(FLOOR_PX + 100);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_NO_ROOM_TEXT);
  });

  it("the keyboard opening under an open view keeps it (shrunk to the reduced minimum) instead of closing 'geometry'", async () => {
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe("391px");
    const frame = await manualFrames();
    watchOf(FLOOR_PX + 100);
    keyboardUp();
    act(() => term.fireResize());
    frame();
    expect(has(VIEW)).toBe(true);
    // The strip is the floor alone (no +3): the view is exactly what the floor leaves.
    expect(q(VIEW).style.height).toBe("100px");
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("closing the keyboard again restores the keyboard-down geometry (the view is not remounted)", async () => {
    mount();
    dragDown();
    await settle();
    const frame = await manualFrames();
    const node = q(VIEW);
    watchOf(FLOOR_PX + 100);
    keyboardUp();
    act(() => term.fireResize());
    frame();
    expect(q(VIEW)).toBe(node);
    Object.assign(geom, { screenTop: 0, screenH: SCREEN_H, watchTop: 0, watchH: 600 });
    setViewport(844);
    act(() => term.fireResize());
    frame();
    expect(q(VIEW)).toBe(node);
    expect(q(VIEW).style.height).toBe("391px");
  });

  it("not even the reduced minimum fits with the keyboard up: it does not open, ONE hint, no second hint on the next drag", async () => {
    mount();
    watchOf(FLOOR_PX + 50);
    keyboardUp();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_KB_NO_ROOM_TEXT);
    dragDown(300, 2);
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
  });

  it("an open view the keyboard leaves no room for closes once with the one-line hint", async () => {
    mount();
    dragDown();
    await settle();
    const frame = await manualFrames();
    watchOf(FLOOR_PX + 50);
    keyboardUp();
    act(() => term.fireResize());
    frame();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_KB_NO_ROOM_TEXT);
  });

  it("a keyboard-down 'geometry' re-clamp close says so (CVPHONE2)", async () => {
    mount();
    dragDown();
    await settle();
    const frame = await manualFrames();
    geom.watchH = 230;
    geom.screenTop = -210;
    act(() => term.fireResize());
    frame();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_NO_ROOM_TEXT);
  });

  it("a pinch zoom (visual viewport scale above 1) is not the keyboard", async () => {
    mount();
    watchOf(FLOOR_PX + 100);
    setViewport(400, 2);
    focusEditable();
    dragDown();
    await settle();
    // Treated as keyboard-down: the normal minimum applies, so no view and the plain hint.
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_NO_ROOM_TEXT);
  });

  it("a shorter visual viewport without a focused editable is not the keyboard", async () => {
    mount();
    watchOf(FLOOR_PX + 100);
    setViewport(400);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  it("the prompt box growing a line re-places the view (one cell shorter) and keeps it open", async () => {
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe("391px");
    const frame = await manualFrames();
    term.promptBox(3); // rule-to-bottom 7 -> 8 rows
    act(() => term.fireResize());
    frame();
    expect(has(VIEW)).toBe(true);
    expect(q(VIEW).style.height).toBe(`${391 - CELL}px`);
  });

  it("the wrap being panned re-measures the open view (a moved grid re-places it, never closes it)", async () => {
    mount();
    dragDown();
    await settle();
    const frame = await manualFrames();
    geom.screenTop = -17;
    act(() => {
      q(".kb-term-phone__wrap").dispatchEvent(new Event("scroll"));
    });
    frame();
    expect(has(VIEW)).toBe(true);
    expect(q(VIEW).style.top).toBe("0px");
    expect(q(VIEW).style.height).toBe("374px");
  });

  describe("no hint when the view was never going to open", () => {
    const CASES: Array<{ name: string; o: MountOpts; setup: () => void; drag?: number }> = [
      { name: "a short drag", o: {}, setup: () => {}, drag: 100 },
      { name: "a non-claude harness", o: { harness: "codex" }, setup: () => {} },
      { name: "no bound session", o: { sid: undefined }, setup: () => {} },
      { name: "Raw terminal", o: {}, setup: () => convPrefs.setRaw("t1", true) },
    ];
    it.each(CASES)("$name: no hint even when there is no room", async ({ o, setup, drag }) => {
      setup();
      mount(o);
      geom.watchH = 200;
      dragDown(drag ?? 300);
      await settle();
      expect(has(VIEW)).toBe(false);
      expect(toast.info).not.toHaveBeenCalled();
    });
  });
});

describe("CVTYPE: a cold first drag resumes when the eligibility read lands", () => {
  const answer = (): void => {
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    act(() => rerender());
  };

  /**
   * `dragDown()` lifts the finger in the same millisecond as its last move, so the release is a FLING and the
   * scroller schedules a coasting frame on the REAL `requestAnimationFrame` (usePhoneScroller startMomentum). Left
   * real, that frame lands whenever the runner next yields a macrotask: if it falls after `scrollToBottom` it
   * scrolls the terminal back UP, which is a new scroll and legitimately opens the view, so a "returned to the
   * bottom" case failed once in a while. These cases hold the frames instead and run them only when the test
   * says so, so the interleaving is chosen, never raced. Install AFTER `mount()` (mount's own frames stay real).
   */
  function holdFrames(): () => void {
    const queued: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => queued.push(cb));
    return () => {
      act(() => {
        for (const cb of queued.splice(0)) cb(0);
      });
    };
  }

  it("the drag ends before the answer, the answer lands within 3 s: the view opens with no second drag", async () => {
    conv.data = undefined;
    mount();
    holdFrames();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    answer();
    await settle();
    expect(has(VIEW)).toBe(true);
  });

  it("a new touch inside the terminal before the answer cancels the deferral", async () => {
    conv.data = undefined;
    mount();
    holdFrames();
    dragDown();
    await settle();
    // A real touch lands on the xterm's own element: the trigger's document listener sees it as other interaction.
    ptr("pointerdown", 7, 100, 100, term.element!);
    ptr("pointerup", 7, 100, 100, term.element!);
    answer();
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  it("returning to the bottom before the answer cancels the deferral", async () => {
    conv.data = undefined;
    mount();
    holdFrames();
    dragDown();
    await settle();
    act(() => term.scrollToBottom());
    answer();
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  describe("a fling that was still coasting (the frame is the discriminator, not the clock)", () => {
    /** A fast drag on a controlled clock: 5 px/ms, released the instant the last move lands. */
    function flingDown(clock: { t: number }): void {
      ptr("pointerdown", 1, 100, 100);
      ptr("pointermove", 1, 100, 110);
      for (let y = 120; y <= 400; y += 10) {
        clock.t += 2;
        ptr("pointermove", 1, 100, y);
      }
      ptr("pointerup", 1, 100, 400);
    }
    async function flung(): Promise<{ clock: { t: number }; frame: () => void }> {
      conv.data = undefined;
      mount();
      const clock = { t: 5000 };
      vi.spyOn(performance, "now").mockImplementation(() => clock.t);
      const frame = holdFrames();
      flingDown(clock);
      await settle();
      expect(has(VIEW)).toBe(false);
      return { clock, frame };
    }
    const K = 8; // openThreshold(30 rows)

    it("the coasting frame after the return to the bottom scrolls up again: that is a new scroll, so the view opens when the answer lands", async () => {
      const { clock, frame } = await flung();
      act(() => term.scrollToBottom());
      clock.t += 100;
      frame(); // the coast resumes from the bottom
      expect(term.viewportY).toBeLessThanOrEqual(term.baseY - K);
      answer();
      await settle();
      expect(has(VIEW)).toBe(true);
    });

    it("the coasting frame after the answer opens it too (the eligibility is already known)", async () => {
      const { clock, frame } = await flung();
      act(() => term.scrollToBottom());
      answer();
      await settle();
      expect(has(VIEW)).toBe(false);
      clock.t += 100;
      frame();
      expect(term.viewportY).toBeLessThanOrEqual(term.baseY - K);
      expect(has(VIEW)).toBe(true);
    });

    it("with the coast never delivered, the return to the bottom cancels the deferral", async () => {
      await flung();
      act(() => term.scrollToBottom());
      answer();
      await settle();
      expect(has(VIEW)).toBe(false);
      // Nothing scrolled it back up: the held frame is the only thing that could have.
      expect(term.viewportY).toBe(term.baseY);
    });
  });

  it("CVPHONE2: an answer 4 s after the drag still opens it (the bound is a cap from the intent, not 3 s)", async () => {
    conv.data = undefined;
    mount();
    holdFrames();
    dragDown();
    await settle();
    const t0 = performance.now();
    vi.spyOn(performance, "now").mockReturnValue(t0 + 4000);
    answer();
    await settle();
    expect(has(VIEW)).toBe(true);
  });

  it("CVPHONE2: an answer later than the 10 s cap does not open it", async () => {
    conv.data = undefined;
    mount();
    holdFrames();
    dragDown();
    await settle();
    const t0 = performance.now();
    vi.spyOn(performance, "now").mockReturnValue(t0 + 11_000);
    answer();
    await settle();
    expect(has(VIEW)).toBe(false);
  });
});

// ---------------------------------------------------------------------------------------------------------
// CVPHONE2 - opens reliably (warm read, refetch, deferral cap, streaming), taller, says why.

describe("CVPHONE2: the eligibility read is warm", () => {
  it("a Claude terminal with a session reads the conversation at mount, before any drag", () => {
    mount();
    expect(conv.reads).toBeGreaterThan(0);
  });
  it.each([
    ["a non-claude harness", { harness: "codex" }],
    ["no bound session", { sid: undefined }],
  ] as Array<[string, MountOpts]>)("%s reads nothing", (_n, o) => {
    mount(o);
    expect(conv.reads).toBe(0);
  });
  it("Raw terminal reads nothing", () => {
    convPrefs.setRaw("t1", true);
    mount();
    expect(conv.reads).toBe(0);
  });
});

describe("CVPHONE2: a failed or empty read is asked again on the next gesture", () => {
  it("an errored read refetches once per gesture, not once per move, and not while fetching", async () => {
    conv.data = undefined;
    conv.error = true;
    mount();
    expect(conv.refetch).not.toHaveBeenCalled();
    dragDown();
    await settle();
    expect(conv.refetch).toHaveBeenCalledTimes(1);
    // A second gesture inside the cooldown does not hammer the server.
    dragDown(300, 2);
    expect(conv.refetch).toHaveBeenCalledTimes(1);
  });

  it("a kind none answer refetches too, again after the cooldown", async () => {
    let now = 1_000_000;
    __setPhoneConvClock(() => now);
    conv.data = { kind: "none" };
    mount();
    dragDown();
    await settle();
    expect(conv.refetch).toHaveBeenCalledTimes(1);
    now += PHONE_CONV_REFETCH_COOLDOWN_MS;
    dragDown(300, 2);
    expect(conv.refetch).toHaveBeenCalledTimes(2);
  });

  it("no refetch while a request is already in flight, or when the read is fine", async () => {
    conv.data = undefined;
    conv.error = true;
    conv.fetching = true;
    mount();
    dragDown();
    await settle();
    expect(conv.refetch).not.toHaveBeenCalled();
    act(() => root?.unmount());
    host?.remove();
    conv.error = false;
    conv.fetching = false;
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    mount();
    dragDown(300, 2);
    expect(conv.refetch).not.toHaveBeenCalled();
  });

  it("the refetch answers ok: the SAME drag's deferral opens the view, no second drag", async () => {
    conv.data = undefined;
    conv.error = true;
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    conv.error = false;
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    act(() => rerender());
    await settle();
    expect(has(VIEW)).toBe(true);
  });
});

describe("CVPHONE2: a stale capture does not refuse a deliberate drag", () => {
  it("the view opens (its footer says stale) and nothing is toasted", async () => {
    conv.live = [liveRow({ holder: "human", since_unix: 5000 })];
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
    expect(toast.info).not.toHaveBeenCalled();
  });
});

describe("CVPHONE2: every refusal says why, once", () => {
  let now = 0;
  beforeEach(() => {
    now = 5_000_000;
    __setPhoneConvClock(() => now);
  });

  it("blocked: refused, one toast, none on the next drag", async () => {
    conv.live = [liveRow({ blocked: true })];
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_BLOCKED_TEXT);
    dragDown(300, 2);
    expect(toast.info).toHaveBeenCalledTimes(1);
  });

  it("the same reason is said again after the cooldown, not before", async () => {
    conv.live = [liveRow({ blocked: true })];
    mount();
    dragDown();
    await settle();
    now += PHONE_CONV_HINT_COOLDOWN_MS - 1;
    dragDown(300, 2);
    expect(toast.info).toHaveBeenCalledTimes(1);
    now += 1;
    dragDown(300, 3);
    expect(toast.info).toHaveBeenCalledTimes(2);
  });

  it("no capture yet (kind none): says so", async () => {
    conv.data = { kind: "none" };
    mount();
    dragDown();
    await settle();
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_NO_CAPTURE_TEXT);
  });

  it("the read failed: says so", async () => {
    conv.data = undefined;
    conv.error = true;
    mount();
    dragDown();
    await settle();
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_READ_FAILED_TEXT);
  });

  it("a drag refused while the read is still pending says why when the read answers none", async () => {
    conv.data = undefined;
    mount();
    dragDown();
    await settle();
    expect(toast.info).not.toHaveBeenCalled();
    conv.data = { kind: "none" };
    act(() => rerender());
    await settle();
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_NO_CAPTURE_TEXT);
  });

  it("a change of reason is said at once (no waiting for the cooldown)", async () => {
    conv.live = [liveRow({ blocked: true })];
    mount();
    dragDown();
    await settle();
    expect(toast.info).toHaveBeenLastCalledWith(PHONE_CONV_BLOCKED_TEXT);
    conv.live = [];
    conv.data = { kind: "none" };
    act(() => rerender());
    dragDown(300, 2);
    expect(toast.info).toHaveBeenCalledTimes(2);
    expect(toast.info).toHaveBeenLastCalledWith(PHONE_CONV_NO_CAPTURE_TEXT);
  });

  it.each([
    ["a short drag", {}, 100, false],
    ["a non-claude harness", { harness: "codex" }, 300, false],
    ["no bound session", { sid: undefined }, 300, false],
    ["Raw terminal", {}, 300, true],
  ] as Array<[string, MountOpts, number, boolean]>)("%s stays silent", async (_n, o, drag, raw) => {
    conv.data = { kind: "none" };
    conv.live = [liveRow({ blocked: true })];
    if (raw) convPrefs.setRaw("t1", true);
    mount(o);
    dragDown(drag);
    await settle();
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("a session turning blocked under an open view closes it and says so", async () => {
    mount();
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
    conv.live = [liveRow({ blocked: true })];
    act(() => rerender());
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledWith(PHONE_CONV_BLOCKED_TEXT);
  });
});

describe("CVPHONE2: taller", () => {
  it("the view starts at the watch top, not at a lower screen top", async () => {
    geom.screenTop = 60;
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.top).toBe("0px");
    // 60 (screen below the watch top) + 510 - 7 rows of 17 px
    expect(q(VIEW).style.height).toBe(`${60 + SCREEN_H - 7 * CELL}px`);
  });

  it("the strip is the prompt box floor exactly, whatever the remembered desktop drag says", async () => {
    convPrefs.setStrip(14);
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe(`${SCREEN_H - 7 * CELL}px`);
  });

  it("the phone view carries no strip divider and a compact flag only when short", async () => {
    mount();
    dragDown();
    await settle();
    expect(q(VIEW).querySelector(".kb-convview__divider")).toBeNull();
  });

  it("no rule row: the cursor formula, never more than the cursor row and the footer", async () => {
    mount();
    for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, `plain ${r}`);
    term.cursorY = 20;
    dragDown();
    await settle();
    // rows - cursorY + 5 = 15 rows of strip (the half-grid cap is 15)
    expect(q(VIEW).style.height).toBe(`${SCREEN_H - 15 * CELL}px`);
  });

  it("the cursor parked above the box (a spinner line) still finds the box from the bottom", async () => {
    mount();
    // rule rows at 23 and 25 (box of one line), the cursor parked on a spinner row above it
    term.cursorY = 18;
    dragDown();
    await settle();
    expect(q(VIEW).style.height).toBe(`${SCREEN_H - 7 * CELL}px`);
  });
});

describe("CVPHONE2: the view follows fullscreen changes", () => {
  it("fullscreenchange re-measures an open view", async () => {
    mount();
    dragDown();
    await settle();
    const frame = await manualFrames();
    expect(q(VIEW).style.height).toBe("391px");
    geom.watchH = 400;
    geom.screenTop = -110;
    act(() => {
      document.dispatchEvent(new Event("fullscreenchange"));
    });
    frame();
    expect(q(VIEW).style.height).toBe(`${-110 + SCREEN_H - 7 * CELL}px`);
  });
});

describe("CVPHONE2: output while the operator reads history never snaps the terminal", () => {
  const proxy = (): HTMLTextAreaElement => host!.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
  function Dock(): ReactElement {
    const d = useDirectInput();
    return createElement("button", { "data-testid": "key", onClick: () => void d?.send("a") });
  }
  /** The follow's frame: a manual queue when `window.requestAnimationFrame` is the one it calls, the real one otherwise. */
  async function followFrame(frame: () => void): Promise<void> {
    frame();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 60));
    });
    frame();
  }
  /** Both manual-pan quiet periods (the follow's 2 s) are over; the drag never flung, so nothing re-arms them. */
  function afterQuietPeriod(): void {
    const t0 = performance.now();
    vi.spyOn(performance, "now").mockReturnValue(t0 + 3000);
  }
  async function readingWithFollow(): Promise<() => void> {
    setPhoneDirectPref(true);
    conv.data = undefined; // the read is still out: the drag is deferred
    mount({ sendInput: () => true, drive: () => createElement(Dock) });
    const frame = await manualFrames();
    act(() => proxy().focus());
    frame();
    // A drag that rests before the finger lifts never flings: no coasting frames re-arm the quiet period.
    ptr("pointerdown", 1, 100, 100);
    ptr("pointermove", 1, 100, 110);
    for (let y = 120; y <= 400; y += 10) ptr("pointermove", 1, 100, y);
    await act(async () => {
      await new Promise((r) => setTimeout(r, 300));
    });
    ptr("pointerup", 1, 100, 400);
    await settle();
    expect(term.viewportY).toBeLessThan(term.baseY);
    expect(has(VIEW)).toBe(false);
    return frame;
  }

  it("a cursor move / output after the follow's quiet period leaves the viewport and the deferral alone, so the view opens when the read lands", async () => {
    const frame = await readingWithFollow();
    const snaps = term.scrollToBottomCalls;
    afterQuietPeriod(); // past SUSPEND_MS
    act(() => term.fireCursor());
    await followFrame(frame);
    expect(term.scrollToBottomCalls).toBe(snaps);
    expect(term.viewportY).toBeLessThan(term.baseY);
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    act(() => rerender());
    await settle();
    expect(has(VIEW)).toBe(true);
  });

  it("negative control: a keystroke ends the reading, and the next cursor move snaps to the bottom", async () => {
    const frame = await readingWithFollow();
    const snaps = term.scrollToBottomCalls;
    afterQuietPeriod();
    act(() => q('[data-testid="key"]').click());
    act(() => term.fireCursor());
    await followFrame(frame);
    expect(term.scrollToBottomCalls).toBeGreaterThan(snaps);
    expect(term.viewportY).toBe(term.baseY);
  });
});

// SCRATCH (DEFERFLAKE): reverted before the final diff.
describe("SCRATCH negative control: the ORIGINAL body, real rAF, the coast lands after the return to the bottom", () => {
  it.each(Array.from({ length: 20 }, (_, i) => i))("original body #%i expects no open", async () => {
    conv.data = undefined;
    mount();
    dragDown();
    await settle();
    act(() => term.scrollToBottom());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 40)); // the real coasting frame lands here
    });
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    act(() => rerender());
    await settle();
    expect(has(VIEW)).toBe(false);
  });
});
describe("SCRATCH loop: the fixed cases, 150 times", () => {
  const answer = (): void => {
    conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
    act(() => rerender());
  };
  it.each(Array.from({ length: 150 }, (_, i) => i))("held #%i", async () => {
    conv.data = undefined;
    mount();
    const queued: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => queued.push(cb));
    dragDown();
    await settle();
    act(() => term.scrollToBottom());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    answer();
    await settle();
    expect(has(VIEW)).toBe(false);
  });
});
