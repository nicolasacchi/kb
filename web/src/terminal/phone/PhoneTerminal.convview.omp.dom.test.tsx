// @vitest-environment jsdom
// OMP-CONV - the phone drag opens the Conversation view for an omp terminal through the
// capability table; the blocked hint names the running agent; a harness without convAutoOpen
// stays silent. Same rig as PhoneTerminal.convview.dom.test.tsx (jsdom has no layout: the
// rects are set by hand).

import { act, createElement, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { FakeTerm } from "../convview/fakeTerm.testkit";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { toast } from "../../lib/toast";
import {
  __resetPhoneConvHints,
  __setPhoneConvClock,
} from "./usePhoneConvView";
import { resetKeyboardBaselineForTests } from "./keyboardOpen";
import { resetPhoneDirectPrefForTest } from "./phoneDirectPref";
import { resetPrefsSnapshotForTests } from "../convview/convViewPrefs";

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

interface MountOpts {
  harness?: string;
  renderer?: "fullscreen";
  sid?: string | undefined;
  drive?: () => ReactElement;
  sendInput?: (d: string) => boolean;
}

function SheetLike(p: { children: ReactElement }): ReactElement {
  // The Sheet registers its close request before anything inside it.
  useCloseRequest(true, () => undefined);
  return p.children;
}

function Harness(p: { o: MountOpts; hostRef: { current: HTMLDivElement | null } }): ReactElement {
  const [mode, setMode] = useState<PhoneMode>("watch");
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

const BLOCKED_OMP = "omp is waiting for you in the terminal.";

describe("OMP-CONV: the phone drag for an omp terminal", () => {
  it("opens the view past K lines", async () => {
    mount({ harness: "omp" });
    expect(has(VIEW)).toBe(false);
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(true);
  });

  it("a short drag still does not open", async () => {
    mount({ harness: "omp" });
    dragDown(100);
    await settle();
    expect(has(VIEW)).toBe(false);
  });

  it("a blocked session is refused with one toast naming omp", async () => {
    conv.live = [liveRow({ blocked: true })];
    mount({ harness: "omp" });
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).toHaveBeenCalledTimes(1);
    expect(toast.info).toHaveBeenCalledWith(BLOCKED_OMP);
  });

  it("claude's blocked hint is unchanged", async () => {
    conv.live = [liveRow({ blocked: true })];
    mount({ harness: "claude" });
    dragDown();
    await settle();
    expect(toast.info).toHaveBeenCalledWith("Claude is waiting for you in the terminal.");
  });

  it("FSR2: a full-screen Claude stays silent: the drag never opens the view, no hint even when blocked", async () => {
    conv.live = [liveRow({ blocked: true })];
    conv.data = { kind: "none" };
    mount({ harness: "claude", renderer: "fullscreen" });
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).not.toHaveBeenCalled();
  });

  it("codex stays silent: no open, no toast, no read", async () => {
    conv.live = [liveRow({ blocked: true })];
    conv.data = { kind: "none" };
    mount({ harness: "codex" });
    dragDown();
    await settle();
    expect(has(VIEW)).toBe(false);
    expect(toast.info).not.toHaveBeenCalled();
  });
});

