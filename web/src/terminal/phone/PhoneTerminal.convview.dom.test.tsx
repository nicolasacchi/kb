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
import { phoneConvBox } from "./usePhoneConvView";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { useDirectInput } from "./directInput";

const conv = vi.hoisted(() => ({
  data: undefined as unknown,
  live: [] as unknown[],
}));

vi.mock("../../components/ConfirmProvider", async (orig) => ({
  ...(await orig<typeof import("../../components/ConfirmProvider")>()),
  useConfirm: () => async () => true,
}));
vi.mock("../../hooks/useConversation", () => ({ useConversation: () => ({ data: conv.data }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: conv.live, loading: false }) }));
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

function ptr(type: string, id: number, x: number, y: number): void {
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

beforeEach(() => {
  window.localStorage.clear();
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
  resetPrefsSnapshotForTests();
  conv.data = { kind: "ok", kb: "k", conversation: { capture_gen: OK_GEN } };
  conv.live = [];
  sheetClosed = 0;
  Object.assign(geom, { screenTop: 0, screenH: SCREEN_H, watchTop: 0, watchH: 600 });
  FakeCloseWatcher.all = [];
  (window as unknown as { CloseWatcher?: unknown }).CloseWatcher = FakeCloseWatcher;
  term = new PhoneFake();
  termView = withNormal(term);
});

afterEach(() => {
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
    // 30 rows, a one-line prompt box: strip 10 rows (170 px), view = 510 - 170.
    expect(v.style.height).toBe("340px");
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
    expect(q(VIEW).style.height).toBe("240px");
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
      name: "a stale capture",
      o: {},
      setup: () => {
        conv.live = [liveRow({ holder: "human", since_unix: 5000 })];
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

  it("a composer / key-bar send (the dock's onTyped) closes", async () => {
    function Dock(p: { onTyped?: () => void }): ReactElement {
      return createElement("button", { "data-testid": "dock-typed", onClick: () => p.onTyped?.() });
    }
    await opened({ drive: () => createElement(Dock, {}) });
    act(() => q('[data-testid="dock-typed"]').click());
    expect(has(VIEW)).toBe(false);
    expect(await reopens()).toBe(true);
  });

  it("a direct input send closes (the shared send path), not term.onData", async () => {
    setPhoneDirectPref(true);
    function Dock(): ReactElement {
      const d = useDirectInput();
      return createElement("button", { "data-testid": "dock-direct", onClick: () => void d?.send("x") });
    }
    const send = vi.fn(() => true);
    await opened({ sendInput: send, drive: () => createElement(Dock) });
    act(() => q('[data-testid="dock-direct"]').click());
    expect(send).toHaveBeenCalledWith("x");
    expect(has(VIEW)).toBe(false);
  });

  it("a send that did not go out leaves the view open", async () => {
    setPhoneDirectPref(true);
    function Dock(): ReactElement {
      const d = useDirectInput();
      return createElement("button", { "data-testid": "dock-direct", onClick: () => void d?.send("x") });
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
    expect(q(VIEW).style.height).toBe("340px");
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
    expect(q(VIEW).style.height).toBe("130px");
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
