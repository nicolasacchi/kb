// @vitest-environment jsdom
// TERMPERF - the open Conversation view on the phone renders with ITS inputs, not with the phone view
// around it: `ConvView` is memoised and `usePhoneConvView` hands it props that keep their identity. The
// view is the real one; only its list is a stub, which counts the view's renders. jsdom has no layout:
// the rects are set by hand, as in PhoneTerminal.convview.dom.test.tsx.

import { act, createElement, forwardRef, useImperativeHandle, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { FakeTerm } from "../convview/fakeTerm.testkit";
import { resetPrefsSnapshotForTests } from "../convview/convViewPrefs";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { toast } from "../../lib/toast";
import { __resetPhoneConvHints } from "./usePhoneConvView";
import { resetKeyboardBaselineForTests } from "./keyboardOpen";
import { resetPhoneDirectPrefForTest } from "./phoneDirectPref";

const view = vi.hoisted(() => ({ renders: 0 }));

vi.mock("../../components/ConfirmProvider", async (orig) => ({
  ...(await orig<typeof import("../../components/ConfirmProvider")>()),
  useConfirm: () => async () => true,
}));
// Partial: the real view's own hooks build their query keys from this module.
vi.mock("../../hooks/useConversation", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useConversation")>()),
  useConversation: () => ({
    data: { kind: "ok", kb: "k", conversation: { capture_gen: "1000-5" } },
    isError: false,
    isFetching: false,
    refetch: () => Promise.resolve(),
  }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
// The real view's own reads, as in ConvView.compact.dom.test.tsx (no query client, no network).
vi.mock("../convview/useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: undefined,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    total: 0,
    loadedFrom: undefined,
    loadOlder: vi.fn(async () => undefined),
  }),
}));
// Partial: the phone view's id-link gate reads the module's probe options too.
vi.mock("../../hooks/useDispatch", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useDispatch")>()),
  useDispatchEnabled: () => false,
}));
vi.mock("../../hooks/useSessionRefs", () => ({
  useSessionFiles: () => ({ data: [] }),
  useSessionCommits: () => ({ data: [] }),
}));
// The view renders its list every time it renders: the stub is the counter.
vi.mock("../convview/ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(_props: object, ref): ReactElement {
    view.renders += 1;
    useImperativeHandle(ref, () => ({
      jumpTo: () => false,
      scrollToEnd: () => undefined,
      scrollByPx: () => undefined,
      isAtEnd: () => true,
      scroller: () => null,
    }));
    return <div data-testid="convview-scroll" className="kb-convview__scroll" />;
  }),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ROWS = 30;
const SCREEN_H = ROWS * 17;
const geom = { watchH: 600 };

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
    screen.getBoundingClientRect = () => rect(0, SCREEN_H);
    el.appendChild(screen);
    super(ROWS, 100, el);
    this.promptBox(1);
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
  const normal = { length: 1, getLine: () => ({ translateToString: () => "x" }) };
  Object.defineProperty(t, "buffer", {
    get() {
      return { active: base.call(t).active, normal };
    },
  });
  return t as unknown as PhoneTerm;
}

let root: Root | null = null;
let host: HTMLElement | null = null;
let term: PhoneFake;
let termView: PhoneTerm;
let rerender: () => void = () => {};

const RAIL: TermRailContextValue = { termId: "t1", harness: "claude", sid: "s1" };
const HOST_REF = { current: null as HTMLDivElement | null };

/** The panel's part: it renders the phone view anew (fresh stream object, fresh caption) on every tick. */
function Harness(): ReactElement {
  const [mode, setMode] = useState<PhoneMode>("watch");
  const [tick, setTick] = useState(0);
  rerender = () => setTick((n) => n + 1);
  return createElement(
    TermRailContext.Provider,
    { value: RAIL },
    createElement(PhoneTerminal, {
      term: termView,
      profile: { cols: 120, rows: ROWS },
      hostRef: HOST_REF,
      mode,
      onMode: setMode,
      stream: { phase: "live", applied: tick, resets: 0, gaps: 0 },
      caption: `live ${tick}`,
    }),
  );
}

const q = (sel: string): HTMLElement => host!.querySelector(sel) as HTMLElement;

function ptr(type: string, x: number, y: number): void {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, {
    pointerId: { value: 1 },
    clientX: { value: x },
    clientY: { value: y },
    pointerType: { value: "touch" },
  });
  act(() => {
    q("[data-kb-term-viewport]").dispatchEvent(ev);
  });
}

/** A finger drag DOWN the terminal (the history scrolls up), far enough to open the view. */
function dragDown(): void {
  ptr("pointerdown", 100, 100);
  for (let y = 110; y <= 400; y += 10) ptr("pointermove", 100, y);
  ptr("pointerup", 100, 400);
}

async function settle(ms = 0): Promise<void> {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

beforeEach(() => {
  vi.spyOn(toast, "info").mockImplementation(() => undefined as never);
  __resetPhoneConvHints();
  resetKeyboardBaselineForTests();
  Object.defineProperty(window, "innerHeight", { configurable: true, value: 844 });
  Object.defineProperty(window, "visualViewport", {
    configurable: true,
    value: { height: 844, scale: 1, addEventListener: () => {}, removeEventListener: () => {} },
  });
  window.localStorage.clear();
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
  resetPrefsSnapshotForTests();
  view.renders = 0;
  geom.watchH = 600;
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
  window.localStorage.clear();
  resetPrefsSnapshotForTests();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe("the open Conversation view and renders of the phone view around it", () => {
  async function opened(): Promise<void> {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(createElement(Harness)));
    q(".kb-term-phone__watch").getBoundingClientRect = () => rect(0, geom.watchH);
    dragDown();
    // The open, its deferred pin and the open effect's first frame.
    await settle(60);
    expect(q('[data-testid="convview"]')).not.toBeNull();
    expect(view.renders).toBeGreaterThan(0);
  }

  it("a render of the host, the caption changing and the More sheet opening do not render the view", async () => {
    await opened();
    const before = view.renders;
    for (let i = 0; i < 5; i += 1) act(() => rerender());
    expect(q('[data-testid="kb-term-caption"]').textContent).toBe("live 5");
    act(() => q('[data-testid="kb-term-phone-more"]').click());
    expect(q('[data-testid="kb-term-phone-more"]').getAttribute("aria-expanded")).toBe("true");
    expect(view.renders).toBe(before);
  });

  it("the callbacks it kept still act: Back to live closes the view after those renders", async () => {
    await opened();
    for (let i = 0; i < 3; i += 1) act(() => rerender());
    act(() => q('[data-testid="convview-back"]').click());
    expect(host!.querySelector(".kb-term-phone__conv")).toBeNull();
  });

  it("a change of its own box (the watch shrinks) does render it", async () => {
    await opened();
    const before = view.renders;
    const height = q(".kb-term-phone__conv").style.height;
    geom.watchH = 300;
    act(() => term.fireResize());
    await settle(60);
    expect(q(".kb-term-phone__conv").style.height).not.toBe(height);
    expect(view.renders).toBeGreaterThan(before);
  });
});
