// @vitest-environment jsdom
// CVVIEW - the Conversation view wired into the desktop panel, with the xterm
// engine, the session machine and the data hooks faked (the real engine's
// onScroll sequencing is the e2e spec's job). Real here: the panel, the pin, the
// geometry math, the view and its DOM.

import { act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Turn } from "../api/generated/Turn";
import type { TermRailContextValue } from "./rail/context";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// ------------------------------------------------------------------ fakes

interface Fake {
  cols: number;
  rows: number;
  viewportY: number;
  baseY: number;
  cursorY: number;
  /** The active buffer's type: "normal" or "alternate". */
  type: string;
  lines: Map<number, string>;
  scrollCbs: Array<() => void>;
  keyHandler?: (ev: Record<string, unknown>) => boolean;
  onDataCb?: (d: string) => void;
  focus: ReturnType<typeof vi.fn>;
  scrollToBottom: ReturnType<typeof vi.fn>;
  fireScroll(): void;
  /** A write was parsed (the panel measures the prompt again). */
  fireWrite(): void;
}
const terms: Fake[] = [];

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./convview/useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols: number;
    rows: number;
    options: Record<string, unknown>;
    element: HTMLElement | undefined;
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    viewportY = 0;
    baseY = 0;
    cursorY = 0;
    type = "normal";
    lines = new Map<number, string>();
    scrollCbs: Array<() => void> = [];
    writeCbs: Array<() => void> = [];
    keyHandler: ((ev: Record<string, unknown>) => boolean) | undefined;
    onDataCb: ((d: string) => void) | undefined;
    focus = vi.fn();
    input = vi.fn((text: string) => this.onDataCb?.(text));
    clearTextureAtlas = vi.fn();
    scrollToBottom = vi.fn(() => {
      this.viewportY = this.baseY;
      this.fireScroll();
    });
    constructor(o: { cols: number; rows: number } & Record<string, unknown>) {
      this.cols = o.cols;
      this.rows = o.rows;
      // All of them, as xterm keeps them: the engine compares the scrollback to know its own Terminal again.
      this.options = { ...o };
      terms.push(this as unknown as Fake);
    }
    get buffer() {
      // eslint-disable-next-line @typescript-eslint/no-this-alias
      const t = this;
      return {
        active: {
          get type() {
            return t.type;
          },
          get viewportY() {
            return t.viewportY;
          },
          get baseY() {
            return t.baseY;
          },
          get cursorY() {
            return t.cursorY;
          },
          get length() {
            return t.baseY + t.rows;
          },
          getLine: (i: number) => {
            const text = t.lines.get(i);
            return text === undefined ? undefined : { translateToString: () => text, isWrapped: false };
          },
        },
        normal: { length: t.baseY + t.rows },
      };
    }
    fireScroll(): void {
      for (const cb of [...this.scrollCbs]) cb();
    }
    hasSelection(): boolean {
      return false;
    }
    clearSelection(): void {}
    getSelection(): string {
      return "";
    }
    registerLinkProvider(): void {}
    onScroll(cb: () => void): { dispose(): void } {
      this.scrollCbs.push(cb);
      return { dispose: () => void (this.scrollCbs = this.scrollCbs.filter((c) => c !== cb)) };
    }
    fireWrite(): void {
      for (const cb of [...this.writeCbs]) cb();
    }
    onWriteParsed(cb: () => void): { dispose(): void } {
      this.writeCbs.push(cb);
      return { dispose: () => void (this.writeCbs = this.writeCbs.filter((c) => c !== cb)) };
    }
    onBell(): void {}
    onTitleChange(): void {}
    onResize(): { dispose(): void } {
      return { dispose() {} };
    }
    blur(): void {}
    scrollLines(): void {}
    select(): void {}
    paste(): void {}
    resize(cols: number, rows: number): void {
      this.cols = cols;
      this.rows = rows;
    }
    open(host: HTMLElement): void {
      const el = document.createElement("div");
      el.className = "xterm";
      const screen = document.createElement("div");
      screen.className = "xterm-screen";
      Object.defineProperty(screen, "offsetWidth", { get: () => this.cols * 8 });
      Object.defineProperty(screen, "offsetHeight", { get: () => this.rows * 17 });
      el.appendChild(screen);
      host.appendChild(el);
      this.element = el;
    }
    loadAddon(): void {}
    attachCustomKeyEventHandler(h: (ev: Record<string, unknown>) => boolean): void {
      this.keyHandler = h;
    }
    onData(cb: (d: string) => void): void {
      this.onDataCb = cb;
    }
    onBinary(): void {}
    reset(): void {}
    write(_d: unknown, done?: () => void): void {
      done?.();
    }
    dispose(): void {}
  },
}));
vi.mock("@xterm/addon-image", () => ({ ImageAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss(): void {} } }));
vi.mock("@xterm/addon-unicode-graphemes", () => ({ UnicodeGraphemesAddon: class {} }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("./replyGuards", () => ({ installReplyGuards: () => {} }));
vi.mock("./pins", () => ({ profileMatchesBundle: () => true }));
vi.mock("./Lightbox", () => ({ Lightbox: () => null }));
vi.mock("./phone/PhoneTerminal", () => ({
  PhoneTerminal: () => null,
  attachTerm: (term: { element?: HTMLElement; open(h: HTMLElement): void }, host: HTMLElement) => {
    if (!term.element) term.open(host);
    else if (term.element.parentElement !== host) host.appendChild(term.element);
  },
}));
vi.mock("./phone/DriveDock", () => ({ DriveDock: () => null }));
vi.mock("./gfx", () => ({
  attachGfx: () => ({
    dispose() {},
    notifyMetricsChanged() {},
    markLive() {},
    onImageDef() {},
    onGfxReset() {},
    onFullJoin() {},
    setTheme() {},
    media: {},
  }),
}));

interface SessionOpts {
  callbacks: { onProfile(p: unknown): void; onState(s: unknown): void };
}
let lastSession: SessionOpts | null = null;
const sendInputMock = vi.fn();
vi.mock("./session", async () => {
  const { FakeTermSession } = await import("./session.testkit");
  return {
    TermSession: class extends FakeTermSession {
      constructor(o: SessionOpts) {
        super();
        lastSession = o;
      }
      sendInput(d: string): boolean {
        sendInputMock(d);
        return true;
      }
    },
  };
});

let liveRows: Array<Record<string, unknown>> = [];
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: liveRows, loading: false }) }));
let termRows: Array<Record<string, unknown>> = [];
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: termRows, isLoading: false }), isHeldTerm: () => false }));
vi.mock("./cellProbe", () => ({ measureCellRatio: () => ({ cellW: 0.6, cellH: 1.32 }) }));
vi.mock("./fonts", async (orig) => ({
  ...(await orig<typeof import("./fonts")>()),
  fontGate: () => ({ ready: Promise.resolve(true), done: Promise.resolve() }),
}));
vi.mock("./theme", () => ({ readTheme: () => ({ background: "#111111" }) }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
const toastErr = vi.fn();
const toastInfo = vi.fn();
const toastOk = vi.fn();
vi.mock("../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: (m: string) => toastOk(m), info: (m: string) => toastInfo(m) } }));

// The conversation read of a press: the request is faked, the query and its cache are the real ones.
const conversationSids: string[] = [];
let conversation: { kind: "ok" | "none" | "fails" } = { kind: "ok" };
/** While set, the request waits for it. */
let conversationLate: Promise<void> | null = null;
const GEN = "1700000000-6";
vi.mock("../api/sessions", async (orig) => ({
  ...(await orig<typeof import("../api/sessions")>()),
  fetchConversation: async (sid: string) => {
    conversationSids.push(sid);
    if (conversationLate) await conversationLate;
    if (conversation.kind === "fails") throw new Error("conversation fetch failed: 500");
    return conversation.kind === "ok" ? { kind: "ok", kb: "k", conversation: { capture_gen: GEN } } : { kind: "none" };
  },
}));
let turnValue: { total: number; captureGen: string; windows: Array<{ from: number; to: number; turns: Turn[] }> } | undefined;
let turnsEnabled: boolean[] = [];
vi.mock("../hooks/useConvTurns", () => ({
  useConvTurns: (_sid: string, o: { enabled: boolean }) => {
    turnsEnabled.push(o.enabled);
    return {
      value: turnValue,
      query: { isPending: false, isError: false, refetch: vi.fn() },
      turnsByOrdinal: new Map(),
      total: turnValue?.total ?? 0,
      loadedFrom: turnValue?.windows[0]?.from,
      visibleCount: turnValue?.windows.flatMap((w) => w.turns).length ?? 0,
      loadOlder: async () => {},
      loadThrough: async () => {},
      loadAll: async () => {},
    };
  },
}));
let filesEnabled: boolean[] = [];
vi.mock("../hooks/useSessionRefs", () => ({
  useSessionFiles: (_s: string, enabled: boolean) => {
    filesEnabled.push(enabled);
    return { data: undefined };
  },
  useSessionCommits: () => ({ data: undefined }),
}));
// SUBAG: the strip's reads are isolated like the other conversation reads; these sessions have no subagents.
vi.mock("../hooks/useConvSubagents", () => ({ useConvSubagents: () => ({ cards: [], reader: null }) }));

import { TerminalPanel } from "./TerminalPanel";
import { clearPool } from "./enginePool";
import { __resetLooked, readMark } from "./looked";
import { TermRailContext } from "./rail/context";
import { PaneContext, paneRole } from "./split/paneContext";
import { RUN_STATE_TITLE } from "./convview/ConvRun";
import { clearConvPlaces } from "./convview/ConvView";
import { resetPrefsSnapshotForTests } from "./convview/convViewPrefs";
import { CONV_HINT_TEXT, CONV_READ_FAILED_TEXT, READER_ALT_SCREEN_TEXT, READER_NO_ROOM_TEXT } from "./convview/useConvViewPanel";
import { rememberReader } from "./convview/readerMemory";
import { findScreenNote } from "./harnessCaps";
import { onLayout } from "./layoutSignal";
import { rigFetch, settle } from "./phone/driveTestkit";
import { __resetTermFont, writeTermFont } from "./termFont";

// ---------------------------------------------------------------- harness

const PROFILE = {
  t: "profile", xterm: "", serialize: "", width: "", image: "", cols: 100, rows: 30, scrollback: 50_000,
  scroll_on_erase_in_display: true, cell_px_w: 8, cell_px_h: 17, theme: null,
};
const ROWS = 30;
const CELL = 17;
const RULE_ROW = ROWS - 8;

let host: HTMLElement | null = null;
let root: Root | null = null;
let rail: TermRailContextValue;
/** What the panel's pane is to the page: alone on it, unless a test says it is one of two. */
let role = paneRole(true, true);
let harness = "claude";
let client: QueryClient;
/** The pane's height (px); the screen is 510 px, so a lower pane crops it. */
let paneH = 700;
/** Where the pane's top stands in the window (px); below zero it is scrolled out of sight. */
let paneTop = 0;
let origRect: typeof Element.prototype.getBoundingClientRect;

const turn = (ordinal: number, role: "human" | "assistant", items: Turn["items"], over: Partial<Turn> = {}): Turn =>
  ({
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role,
    ts: null,
    sidechain: false,
    agent_id: null,
    items,
    raw_lines: [ordinal],
    ...over,
  }) as Turn;

function seedTurns(): void {
  const turns = [
    turn(0, "human", [{ item: "Prose", text: "first question about parser" }]),
    turn(1, "assistant", [
      { item: "Prose", text: "answer one" },
      {
        item: "ToolCall",
        name: "Bash",
        kind: "shell",
        headline: "ls -la",
        input_view: {} as never,
        result: { preview: "ok", is_error: false, raw: "full output of ls" },
        unpaired: false,
        path_for_link: null,
      },
    ]),
    turn(2, "human", [{ item: "Prose", text: "second question" }]),
    turn(3, "assistant", [{ item: "Prose", text: "answer two" }]),
    turn(4, "assistant", [{ item: "Prose", text: "side work" }], { sidechain: true, agent_id: "a1" }),
  ];
  turnValue = { total: 7, captureGen: GEN, windows: [{ from: 0, to: 4, turns }] };
}

beforeEach(() => {
  clearPool();
  window.localStorage.clear();
  resetPrefsSnapshotForTests();
  clearConvPlaces();
  rememberReader("abcd1234", false);
  __resetTermFont();
  terms.length = 0;
  lastSession = null;
  sendInputMock.mockReset();
  toastErr.mockReset();
  toastInfo.mockReset();
  toastOk.mockReset();
  conversationLate = null;
  conversationSids.length = 0;
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  paneH = 700;
  paneTop = 0;
  turnsEnabled = [];
  filesEnabled = [];
  conversation = { kind: "ok" };
  liveRows = [];
  termRows = [];
  harness = "claude";
  rail = { termId: "abcd1234", harness: "claude", sid: "s1" };
  role = paneRole(true, true);
  seedTurns();
  rigFetch();
  origRect = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    const box = (top: number, height: number): DOMRect =>
      ({ top, height, bottom: top + height, left: 0, right: 800, width: 800, x: 0, y: top, toJSON() {} }) as DOMRect;
    // The screen moves with its element's transform and its host's scroll offset, as in a browser.
    if (this.classList.contains("xterm-screen")) {
      const el = this.parentElement as HTMLElement;
      return box((parseFloat(el.style.transform.slice("translateY(".length)) || 0) - el.parentElement!.scrollTop, ROWS * CELL);
    }
    if (this.classList.contains("kb-term__pane")) return box(paneTop, paneH);
    return origRect.call(this);
  };
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 1400 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 800 });
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  };
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: vi.fn(async () => {}) } });
});

afterEach(() => {
  act(() => root?.unmount());
  clearPool();
  host?.remove();
  host = root = null;
  Element.prototype.getBoundingClientRect = origRect;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientHeight;
  vi.unstubAllGlobals();
  window.getSelection()?.removeAllRanges();
});

const tree = () => (
  <QueryClientProvider client={client}>
    <TermRailContext.Provider value={rail}>
      <PaneContext.Provider value={role}>
        <TerminalPanel termId="abcd1234" sid="s1" harness={harness} />
      </PaneContext.Provider>
    </TermRailContext.Provider>
  </QueryClientProvider>
);

async function mountPanel(): Promise<Fake> {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(tree()));
  await settle(4);
  act(() => lastSession!.callbacks.onState({ phase: "live", epoch: "e", applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
  act(() => lastSession!.callbacks.onProfile(PROFILE));
  await settle(2);
  const term = terms[0];
  // A screen with a claude-style prompt box: the top rule sits 8 rows above the bottom.
  term.baseY = 200;
  term.viewportY = 200;
  for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, `output ${r}`);
  term.lines.set(term.baseY + RULE_ROW, "─".repeat(60));
  term.cursorY = RULE_ROW + 1;
  act(() => term.fireScroll());
  return term;
}

/** Render again with what the faked hooks say now: a new client reaches the memoised view too. */
async function rerender(): Promise<void> {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() => root!.render(tree()));
  await settle(2);
}

const q = (sel: string): HTMLElement | null => host!.querySelector<HTMLElement>(sel);
const view = (): HTMLElement | null => q("[data-kb-convview]");
const tid = (id: string): HTMLElement | null => q(`[data-testid="${id}"]`);

// The view opens by the title bar's icon, or by its row of the More menu (a popover that closes after a press).
async function openByIcon(): Promise<void> {
  act(() => tid("kb-term-bar-conversation")!.click());
  await settle(3);
}
async function openManual(): Promise<void> {
  act(() => tid("kb-term-more")!.click());
  act(() => tid("kb-term-conversation")!.click());
  await settle(3);
}

const chord = (key: string): Record<string, unknown> => ({ type: "keydown", key, shiftKey: true, ctrlKey: false, metaKey: false, altKey: false, preventDefault: vi.fn() });

function wheel(target: Element, deltaY: number): void {
  target.dispatchEvent(new WheelEvent("wheel", { deltaY, bubbles: true, cancelable: true }));
}

// ------------------------------------------------------------------ tests

describe("open and close", () => {
  it("is not rendered at all while closed; the title bar's icon opens it, says so, and closes it again", async () => {
    const term = await mountPanel();
    expect(view()).toBeNull();
    expect(conversationSids).toEqual([]);
    await openByIcon();
    expect(view()).not.toBeNull();
    expect(view()!.getAttribute("role")).toBe("region");
    expect(view()!.hasAttribute("data-kb-wheel-own")).toBe(true);
    expect(tid("kb-term-bar-conversation")!.getAttribute("aria-pressed")).toBe("true");
    term.focus.mockClear();
    act(() => tid("kb-term-bar-conversation")!.click());
    expect(view()).toBeNull();
    expect(term.focus).toHaveBeenCalled();
  });

  it("the More row is the same action", async () => {
    await mountPanel();
    await openManual();
    expect(view()).not.toBeNull();
    await openManual();
    expect(view()).toBeNull();
  });

  it("no scroll of the terminal opens it or reads the conversation: wheel, keys and scrollbar are xterm's", async () => {
    const term = await mountPanel();
    for (let i = 0; i < 5; i += 1) act(() => wheel(q("[data-kb-term]")!, -300));
    act(() => {
      term.viewportY = 20;
      term.fireScroll();
    });
    expect(term.keyHandler!(chord("PageUp"))).toBe(true);
    await settle(3);
    expect(view()).toBeNull();
    expect(term.viewportY).toBe(20);
    expect(conversationSids).toEqual([]);
  });

  it("sizes the view to the strip: the bottom edge is a row boundary and the strip keeps the prompt box", async () => {
    await mountPanel();
    await openManual();
    // floor = rows - ruleRow = 8, default strip = floor + 3 = 11 rows.
    const h = parseFloat(view()!.style.height);
    expect(h).toBe((ROWS - 11) * CELL);
    expect(view()!.querySelector('[data-testid="convview-divider"]')!.getAttribute("aria-valuenow")).toBe("11");
  });

  it("is mounted BEFORE the state overlay (equal --z-float: DOM order decides)", async () => {
    await mountPanel();
    act(() => lastSession!.callbacks.onState({ phase: "reconnecting", epoch: "e", applied: 0, resets: 0, gaps: 0, attempt: 1, caption: "reconnecting", exitCode: null, blockedReason: null }));
    await openManual();
    const overlay = q(".kb-term-state-overlay");
    expect(overlay).not.toBeNull();
    expect(view()!.compareDocumentPosition(overlay!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(view()!.parentElement).toBe(overlay!.parentElement);
  });

  it("Close closes it and hands the keyboard back to the terminal", async () => {
    const term = await mountPanel();
    await openManual();
    term.focus.mockClear();
    act(() => tid("convview-close")!.click());
    expect(view()).toBeNull();
    expect(term.focus).toHaveBeenCalled();
  });

  it("Enter and Esc typed in the terminal are the agent's and close nothing", async () => {
    const term = await mountPanel();
    await openManual();
    const ev = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => void q("[data-kb-term]")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(false);
    act(() => term.onDataCb!("\u001b"));
    act(() => term.onDataCb!("\r"));
    expect(sendInputMock.mock.calls.map((c) => c[0])).toEqual(["\u001b", "\r"]);
    expect(view()).not.toBeNull();
  });

  it("Esc with the keyboard inside it closes it; an open find takes its own Esc first and keeps the keyboard inside", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("convview-find-input")!.focus());
    await settle(1);
    const esc = (el: Element): void => act(() => void el.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
    esc(document.activeElement!);
    expect(view()).not.toBeNull();
    expect(document.activeElement).toBe(tid("convview-scroll"));
    esc(document.activeElement!);
    expect(view()).toBeNull();
    expect(sendInputMock).not.toHaveBeenCalled();
  });

  it("a wheel past either end closes nothing", async () => {
    await mountPanel();
    await openManual();
    for (const dy of [600, 600, 600, -600, -600]) {
      act(() => wheel(tid("convview-scroll")!, dy));
      act(() => wheel(q(".xterm-screen")!, dy));
    }
    expect(view()).not.toBeNull();
  });

  it("a permission question closes nothing; the footer names it", async () => {
    await mountPanel();
    await openManual();
    liveRows = [{ session_id: "s1", holder: "agent", state: "working", blocked: true, since_unix: 1_700_000_100 }];
    await rerender();
    expect(tid("convview-footer")!.textContent).toBe("Claude is waiting for you in the terminal");
  });

  it("the panel's Find is the view's own while it is open, and the terminal's while it is closed", async () => {
    await mountPanel();
    act(() => tid("kb-term-find-toggle")!.click());
    expect(tid("kb-term-find-input")).not.toBeNull();
    await openByIcon();
    // Opening the view ends the terminal's find.
    expect(tid("kb-term-find-input")).toBeNull();
    // With the reader open the icon is an action, not a switch: each press goes to the reader's find.
    expect(tid("kb-term-find-toggle")!.hasAttribute("aria-pressed")).toBe(false);
    for (let press = 0; press < 2; press += 1) {
      act(() => tid("convview-scroll")!.focus());
      act(() => tid("kb-term-find-toggle")!.click());
      await settle(1);
      expect(view()).not.toBeNull();
      expect(tid("kb-term-find-input")).toBeNull();
      expect(document.activeElement).toBe(tid("convview-find-input"));
    }
    act(() => tid("convview-close")!.click());
    expect(tid("kb-term-find-toggle")!.getAttribute("aria-pressed")).toBe("false");
  });

  it("the two pairs of text sizes have their own names while the reader is open", async () => {
    await mountPanel();
    const title = (id: string): string => tid(id)!.title;
    expect(title("kb-term-bar-fontUp")).toBe("Larger text, now 14 px");
    await openManual();
    expect(title("kb-term-bar-fontUp")).toBe("Larger terminal text, now 14 px");
    expect(title("kb-term-bar-fontDown")).toBe("Smaller terminal text, now 14 px");
    expect(tid("convview-font-up")!.getAttribute("aria-label")).toBe("Larger conversation text");
    expect(tid("convview-font-down")!.getAttribute("aria-label")).toBe("Smaller conversation text");
    expect(title("convview-font-up")).toMatch(/^Larger conversation text, now \d+ px$/);
    expect(title("convview-font-down")).toMatch(/^Smaller conversation text, now \d+ px$/);
  });

  it("a lost binding does not close it, and offers no Run there: the session it reads may be another terminal's", async () => {
    turnValue!.windows[0].turns[3].items = [{ item: "Prose", text: "answer two\n\n```bash\nnpm test\n```" }];
    liveRows = [{ session_id: "s1", holder: "human", state: "waiting", blocked: false, since_unix: 1_700_000_100 }];
    await mountPanel();
    await openManual();
    expect(tid("convmd-run")!.hasAttribute("aria-disabled")).toBe(false);
    rail = { ...rail, sid: undefined };
    await rerender();
    expect(view()!.textContent).toContain("answer two");
    expect(tid("convmd-run")!.getAttribute("aria-disabled")).toBe("true");
    expect(tid("convmd-run")!.title).toBe(RUN_STATE_TITLE.unknown);
  });
});

describe("full screen", () => {
  const mode = (): string | null => tid("kb-terminal")!.getAttribute("data-kb-reader");

  it("is how it opens: the panel wears the box, no full screen of its own, and no grid is taken", async () => {
    const net = rigFetch();
    await mountPanel();
    await openManual();
    const before = net.calls.length;
    expect(mode()).toBe("full");
    expect(view()!.hasAttribute("data-full")).toBe(true);
    expect(tid("kb-terminal")!.hasAttribute("data-kb-cover")).toBe(false);
    expect(tid("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(false);
    // The bar says what the hidden title bar said: a state in words, and a name.
    expect(tid("convview-head")!.textContent).toMatch(/idle/);
    await settle(3);
    expect(net.calls.slice(before).filter((c) => /take-size/.test(c.url))).toEqual([]);
  });

  it("takes the page behind it out of reach while it covers the window, and gives it back in the pane, on Close and when the panel goes", async () => {
    const behind = document.createElement("nav");
    document.body.prepend(behind);
    const covered = (): boolean => behind.hasAttribute("inert");
    try {
      await mountPanel();
      await openManual();
      expect(mode()).toBe("full");
      expect(covered()).toBe(true);
      expect(view()!.closest("[inert]")).toBeNull();
      act(() => tid("convview-full")!.click());
      expect(mode()).toBe("pane");
      expect(covered()).toBe(false);
      act(() => tid("convview-full")!.click());
      expect(covered()).toBe(true);
      act(() => tid("convview-close")!.click());
      expect(covered()).toBe(false);
      await openByIcon();
      expect(covered()).toBe(true);
      act(() => root!.unmount());
      expect(covered()).toBe(false);
    } finally {
      behind.remove();
    }
  });

  it("fills the window, which is not the page's full screen: that has its own button in the view's bar, and its end shows the conversation in the pane", async () => {
    const page = (): HTMLElement | null => tid("convview-page-full");
    await mountPanel();
    await openManual();
    expect(tid("convview-full")!.getAttribute("aria-label")).toBe("Show in the pane");
    expect(page()!.getAttribute("aria-label")).toBe("Full screen");
    act(() => tid("convview-full")!.click());
    expect(tid("convview-full")!.getAttribute("aria-label")).toBe("Fill the window");
    // The title bar is there again, with the button of its own.
    expect(page()).toBeNull();
    act(() => tid("convview-full")!.click());
    const stored = window.localStorage.getItem("kb-term-convview-full");
    await act(async () => page()!.click());
    expect(mode()).toBe("full");
    expect(page()!.getAttribute("aria-label")).toBe("Exit full screen");
    expect(tid("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(true);
    // Left with the keyboard: the button goes, and the title bar's own has the focus.
    page()!.focus();
    await act(async () => page()!.click());
    expect(document.activeElement).toBe(tid("kb-term-fullscreen"));
    expect(tid("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(false);
    expect(mode()).toBe("pane");
    expect(window.localStorage.getItem("kb-term-convview-full")).toBe(stored);
  });

  describe("an ask while the panel covers the window", () => {
    const row = (over: Record<string, unknown> = {}): Record<string, unknown> => ({ session_id: "s1", holder: "agent", state: "working", blocked: false, since_unix: 1_700_000_100, ...over });
    const ask = row({ blocked: true, request: { kind: "permission", tool: "Bash", summary: "Run cargo test" } });
    const said = (): string => tid("kb-term-announce")!.textContent!;

    it.each(["reader", "overlay"] as const)("the panel says it (%s), once, and takes it back when it is answered or the page is back", async (cover) => {
      liveRows = [row()];
      await mountPanel();
      if (cover === "reader") await openManual();
      else await act(async () => tid("kb-term-fullscreen")!.click());
      expect(said()).toBe("");
      liveRows = [ask];
      await rerender();
      expect(said()).toBe("Needs you: Run cargo test");
      liveRows = [row()];
      await rerender();
      expect(said()).toBe("");
      // The same ask again is a new one.
      liveRows = [ask];
      await rerender();
      expect(said()).toBe("Needs you: Run cargo test");
      // The notice is back with the page: the sentence is not left there beside it.
      await act(async () => tid(cover === "reader" ? "convview-full" : "kb-term-fullscreen")!.click());
      expect(said()).toBe("");
    });

    it("one that came before the cover was said by the notice: covering the window does not repeat it", async () => {
      liveRows = [ask];
      await mountPanel();
      expect(said()).toBe("");
      await openManual();
      expect(mode()).toBe("full");
      expect(said()).toBe("");
      // A question that replaces it is new.
      liveRows = [row({ blocked: true, request: { kind: "question", question: "Which db?" } })];
      await rerender();
      expect(said()).toBe("Needs you: Which db?");
    });

    it("a request nobody knows is said without a text, and a guessed session is not spoken for", async () => {
      liveRows = [row()];
      await mountPanel();
      await openManual();
      liveRows = [row({ blocked: true })];
      await rerender();
      expect(said()).toBe("Needs you");
      rail = { ...rail, presumed: true };
      await rerender();
      expect(said()).toBe("");
    });
  });

  describe("a reader that comes back full screen with its terminal", () => {
    /** Mounts with the keyboard on a link of the page, or inside a dialog above it. */
    async function comeBack(role?: string): Promise<{ term: Fake; at: HTMLElement; remove(): void }> {
      const beside = document.createElement("div");
      if (role) beside.setAttribute("role", role);
      const at = document.createElement("button");
      beside.append(at);
      document.body.prepend(beside);
      at.focus();
      rememberReader("abcd1234", true);
      const term = await mountPanel();
      expect(mode()).toBe("full");
      return { term, at, remove: () => beside.remove() };
    }

    it("takes the keyboard from the page it covers", async () => {
      const { term, at, remove } = await comeBack();
      try {
        expect(at.closest("[inert]")).not.toBeNull();
        expect(term.focus).toHaveBeenCalledTimes(1);
      } finally {
        remove();
      }
    });

    it("leaves it to a dialog above the panel", async () => {
      const { term, remove } = await comeBack("dialog");
      try {
        expect(term.focus).not.toHaveBeenCalled();
      } finally {
        remove();
      }
    });

    it("raises no soft keyboard on a touch device", async () => {
      vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(pointer: coarse)", media: query, addEventListener() {}, removeEventListener() {} }));
      const { term, remove } = await comeBack();
      try {
        expect(term.focus).not.toHaveBeenCalled();
      } finally {
        remove();
      }
    });
  });

  it("one button switches to the pane; the choice is remembered and the layout is announced once per leave", async () => {
    const heard = vi.fn();
    const stop = onLayout(heard);
    try {
      await mountPanel();
      await openManual();
      act(() => tid("convview-full")!.click());
      expect(mode()).toBe("pane");
      expect(tid("convview-head")).toBeNull();
      expect(heard.mock.calls).toEqual([["reader", "abcd1234"]]);
      expect(window.localStorage.getItem("kb-term-convview-full")).toBe("0");
      act(() => tid("convview-close")!.click());
      expect(mode()).toBeNull();
      await openByIcon();
      expect(mode()).toBe("pane");
      // Closing from the pane leaves no full screen: nothing to announce.
      expect(heard).toHaveBeenCalledTimes(1);
      act(() => tid("convview-full")!.click());
      act(() => tid("convview-close")!.click());
      expect(heard).toHaveBeenCalledTimes(2);
    } finally {
      stop();
    }
  });
});

describe("beside another terminal, only the active pane covers the page", () => {
  const mode = (): string | null => tid("kb-terminal")!.getAttribute("data-kb-reader");
  const ACTIVE = paneRole(true, false);
  const OTHER = paneRole(false, false);

  it.each(["reader", "overlay"] as const)("the pane that is not the active one any more covers nothing (%s); active again, the page's full screen is its own, the reader stays in the pane", async (cover) => {
    role = ACTIVE;
    const beside = document.createElement("div");
    document.body.prepend(beside);
    try {
      await mountPanel();
      if (cover === "reader") await openManual();
      else await act(async () => tid("kb-term-fullscreen")!.click());
      const covers = (): boolean => tid("kb-terminal")!.dataset.kbReader === "full" || tid("kb-terminal")!.hasAttribute("data-kb-cover");
      expect(covers()).toBe(true);
      expect(beside.hasAttribute("inert")).toBe(true);
      role = OTHER;
      await rerender();
      expect(covers()).toBe(false);
      expect(beside.hasAttribute("inert")).toBe(false);
      if (cover === "reader") expect(view()).not.toBeNull();
      role = ACTIVE;
      await rerender();
      expect(covers()).toBe(cover === "overlay");
      // Not the reader's own choice: the next conversation opens as they had it.
      expect(window.localStorage.getItem("kb-term-convview-full")).not.toBe("0");
    } finally {
      beside.remove();
    }
  });

  it("two that come back with their readers open: the active one covers the page, the other one is in its pane", async () => {
    role = OTHER;
    rememberReader("abcd1234", true);
    await mountPanel();
    expect(mode()).toBe("pane");
  });

  it("a slow answer to a press does not take the keyboard back, nor the window, once the reader went to the other pane", async () => {
    role = ACTIVE;
    let answer = (): void => {};
    conversationLate = new Promise((done) => (answer = done));
    const term = await mountPanel();
    await openManual();
    expect(view()).toBeNull();
    role = OTHER;
    act(() => root!.render(tree()));
    term.focus.mockClear();
    await act(async () => answer());
    await settle(3);
    expect(mode()).toBe("pane");
    expect(term.focus).not.toHaveBeenCalled();
  });
});

describe("coming back", () => {
  /** Away and back: the terminal is kept, the panel is a new one. */
  async function remount(): Promise<Fake> {
    act(() => root!.unmount());
    host!.remove();
    const term = await mountPanel();
    expect(terms).toHaveLength(1);
    return term;
  }

  it("the kept terminal is not left moved down: the panel that goes undoes what its view did", async () => {
    const term = await mountPanel();
    for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, "");
    term.lines.set(term.baseY + 4, "─".repeat(60));
    term.lines.set(term.baseY + 5, "> ");
    term.lines.set(term.baseY + 6, "─".repeat(60));
    term.cursorY = 5;
    await openManual();
    const xterm = q(".xterm")!;
    expect(xterm.style.transform).toBe(`translateY(${23 * CELL}px)`);
    act(() => root!.unmount());
    expect(xterm.isConnected).toBe(true);
    expect(xterm.style.transform).toBe("");
  });

  it("a terminal left with it open has it open again, without a press; one that was closed does not", async () => {
    await mountPanel();
    await openManual();
    await remount();
    expect(view()).not.toBeNull();
    act(() => tid("convview-close")!.click());
    await remount();
    expect(view()).toBeNull();
  });
});

describe("the view's contents", () => {
  it("mounts the turn and refs reads only once open", async () => {
    await mountPanel();
    expect(turnsEnabled).toEqual([]);
    expect(filesEnabled).toEqual([]);
    await openManual();
    expect(turnsEnabled).toContain(true);
    expect(filesEnabled).toContain(true);
  });

  it("shows operator and assistant turns, hides subagent turns and says so", async () => {
    await mountPanel();
    await openManual();
    expect(view()!.textContent).toContain("first question about parser");
    expect(view()!.textContent).toContain("answer two");
    expect(view()!.textContent).not.toContain("side work");
    expect(tid("convview-caption")!.textContent).toBe("Showing the last 4 of 7 turns · 1 subagent turn not shown");
  });

  it("kind chips toggle open/folded for the whole kind and the choice is remembered", async () => {
    await mountPanel();
    await openManual();
    // Shell is folded by default: the command is a fold line, not an expanded row.
    expect(view()!.querySelectorAll('[data-testid="convview-fold"]').length).toBe(1);
    expect(tid("convview-show-full")).toBeNull();
    act(() => tid("convview-kind-shell")!.click());
    expect(view()!.querySelectorAll('[data-testid="convview-fold"]').length).toBe(0);
    expect(tid("convview-show-full")).not.toBeNull();
    expect(JSON.parse(window.localStorage.getItem("kb-term-convview-kinds")!)).toEqual({ shell: "open" });
    // Mine can be folded too.
    act(() => tid("convview-kind-mine")!.click());
    const folds = Array.from(view()!.querySelectorAll('[data-kb-kind="mine"][data-testid="convview-fold"]'));
    expect(folds.length).toBe(2);
    expect(folds[0].textContent).toContain("first question about parser");
  });

  it("a fold line expands on its own, in memory", async () => {
    await mountPanel();
    await openManual();
    const fold = view()!.querySelector<HTMLElement>('[data-testid="convview-fold"]')!;
    expect(fold.textContent).toContain("ls -la");
    act(() => fold.click());
    expect(view()!.querySelectorAll('[data-testid="convview-fold"]').length).toBe(0);
    expect(view()!.textContent).toContain("ls -la");
  });

  it("Show full result mounts the raw text in a bounded pre", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("convview-kind-shell")!.click());
    act(() => tid("convview-show-full")!.click());
    const pre = tid("convview-raw")!;
    expect(pre.tagName).toBe("PRE");
    expect(pre.textContent).toBe("full output of ls");
  });

  it("Copy answer copies only the assistant prose and says tool output is excluded", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("convview-kind-shell")!.click());
    const btn = view()!.querySelectorAll<HTMLElement>('[data-testid="convview-copy-answer"]')[0];
    expect(btn.title).toContain("Tool output is not included");
    await act(async () => btn.click());
    expect((navigator.clipboard.writeText as ReturnType<typeof vi.fn>).mock.calls.at(-1)![0]).toBe("answer one");
    const prompt = view()!.querySelectorAll<HTMLElement>('[data-testid="convview-copy-prompt"]')[0];
    await act(async () => prompt.click());
    expect((navigator.clipboard.writeText as ReturnType<typeof vi.fn>).mock.calls.at(-1)![0]).toBe("first question about parser");
  });

  it("a presumed binding keeps its caption as the first row", async () => {
    rail = { ...rail, presumed: true };
    await mountPanel();
    await openManual();
    const scroll = tid("convview-scroll")!;
    const caption = scroll.querySelector('[data-testid="binding-caption"]');
    expect(caption).not.toBeNull();
    expect(scroll.firstElementChild!.contains(caption)).toBe(true);
  });
});

describe("footer and banner", () => {
  const NOW_S = 1_700_000_000;

  it("working: the banner says the answer is only in the terminal and the footer shows the live line", async () => {
    liveRows = [{ session_id: "s1", holder: "agent", state: "working", blocked: false, since_unix: NOW_S, last_line: "compiling the thing" }];
    await mountPanel();
    await openManual();
    expect(tid("convview-banner")!.textContent).toContain("The current answer is only in the terminal.");
    expect(tid("convview-footer")!.textContent).toBe("In progress: compiling the thing");
    expect(tid("convview-footer")!.getAttribute("data-state")).toBe("working");
  });

  it("idle: the capture age plus the live-capture hint, no banner", async () => {
    liveRows = [{ session_id: "s1", holder: "human", state: "waiting", blocked: false, since_unix: NOW_S + 30 }];
    await mountPanel();
    await openManual();
    expect(tid("convview-banner")).toBeNull();
    const f = tid("convview-footer")!;
    expect(f.getAttribute("data-state")).toBe("idle");
    // Two sentences, with a full stop between them.
    expect(f.textContent).toMatch(/^As of last capture, [^.]+\. Live capture may be off: new turns appear after the next capture\.$/);
  });

  it("stale (human-held, capture older than the turn's end by > 120 s): warning-styled, and it opens all the same", async () => {
    liveRows = [{ session_id: "s1", holder: "human", state: "waiting", blocked: false, since_unix: NOW_S + 300 }];
    await mountPanel();
    await openManual();
    const f = tid("convview-footer")!;
    expect(f.getAttribute("data-state")).toBe("stale");
    expect(f.className).toContain("kb-convview__footer--stale");
  });
});

describe("focus and copy", () => {
  it("controls keep the terminal's focus (mousedown default prevented)", async () => {
    await mountPanel();
    await openManual();
    const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    act(() => void tid("convview-kind-tools")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(true);
  });

  it("a mouseup with a collapsed selection gives the keyboard back; with a selection it does not", async () => {
    const term = await mountPanel();
    await openManual();
    term.focus.mockClear();
    act(() => void view()!.dispatchEvent(new MouseEvent("mouseup", { bubbles: true })));
    expect(term.focus).toHaveBeenCalledTimes(1);
    term.focus.mockClear();
    const text = view()!.querySelector(".kb-convview__item")!.firstChild!;
    const range = document.createRange();
    range.selectNodeContents(text);
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);
    expect(window.getSelection()!.isCollapsed).toBe(false);
    act(() => void view()!.dispatchEvent(new MouseEvent("mouseup", { bubbles: true })));
    expect(term.focus).not.toHaveBeenCalled();
  });

  it("Ctrl+C with a selection inside the view copies it and sends no ^C", async () => {
    const term = await mountPanel();
    await openManual();
    const text = view()!.querySelector(".kb-convview__item")!.firstChild!;
    const range = document.createRange();
    range.selectNodeContents(text);
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);
    const preventDefault = vi.fn();
    const handled = term.keyHandler!({ type: "keydown", key: "c", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false, preventDefault });
    await settle(2);
    expect(handled).toBe(false);
    expect(preventDefault).toHaveBeenCalled();
    expect((navigator.clipboard.writeText as ReturnType<typeof vi.fn>).mock.calls.at(-1)![0]).toBe(window.getSelection()!.toString());
    expect(sendInputMock).not.toHaveBeenCalled();
  });

  it("a terminal selection that the view hides is dropped and Ctrl+C is ^C; a visible one is copied", async () => {
    const term = await mountPanel();
    await openManual();
    let selected = true;
    let row = 0;
    Object.assign(term, {
      hasSelection: () => selected,
      clearSelection: () => void (selected = false),
      getSelection: () => "picked",
      getSelectionPosition: () => ({ start: { x: 0, y: row }, end: { x: 3, y: row } }),
    });
    const screen = host!.querySelector(".xterm-screen")!.getBoundingClientRect();
    view()!.getBoundingClientRect = () => ({ bottom: screen.top + screen.height / 2 }) as DOMRect;
    const ctrlC = () => term.keyHandler!({ type: "keydown", key: "c", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false, preventDefault: vi.fn() });
    const written = navigator.clipboard.writeText as ReturnType<typeof vi.fn>;

    row = term.viewportY;
    written.mockClear();
    expect(ctrlC()).toBe(true);
    expect(selected).toBe(false);
    expect(written).not.toHaveBeenCalled();

    selected = true;
    row = term.viewportY + term.rows - 1;
    expect(ctrlC()).toBe(false);
    await settle(2);
    expect(written).toHaveBeenCalledWith("picked");
  });

  it("without a selection in the view Ctrl+C is left to the terminal (^C)", async () => {
    const term = await mountPanel();
    await openManual();
    window.getSelection()!.removeAllRanges();
    const handled = term.keyHandler!({ type: "keydown", key: "c", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false, preventDefault: vi.fn() });
    expect(handled).toBe(true);
  });

  it("a printable key pressed over a selection is typed into the prompt once, and gives the terminal the keyboard; the page never hears it", async () => {
    const term = await mountPanel();
    await openManual();
    const page = vi.fn();
    document.addEventListener("keydown", page);
    const range = document.createRange();
    range.selectNodeContents(view()!.querySelector(".kb-convview__item")!);
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);
    term.focus.mockClear();
    const ev = new KeyboardEvent("keydown", { key: "/", bubbles: true, cancelable: true });
    act(() => void tid("convview-scroll")!.dispatchEvent(ev));
    document.removeEventListener("keydown", page);
    expect(term.focus).toHaveBeenCalledTimes(1);
    // Prevented: the browser must not type it a second time into what has the keyboard now.
    expect(ev.defaultPrevented).toBe(true);
    expect(sendInputMock.mock.calls.map((c) => c[0])).toEqual(["/"]);
    expect(page).not.toHaveBeenCalled();
  });

  it("Copy conversation copies every loaded turn and says that older ones are missing", async () => {
    turnValue = { ...turnValue!, windows: [{ ...turnValue!.windows[0], from: 2 }] };
    await mountPanel();
    await openManual();
    await act(async () => tid("convview-copy-all")!.click());
    expect((navigator.clipboard.writeText as ReturnType<typeof vi.fn>).mock.calls.at(-1)![0]).toBe(
      "**You**\n\nfirst question about parser\n\n**Claude**\n\nanswer one\n\n**You**\n\nsecond question\n\n**Claude**\n\nanswer two\n",
    );
    expect(toastOk).toHaveBeenCalledWith("Copied 4 turns. Older turns are not loaded, so they are not in it.");
  });
});

describe("text size", () => {
  const size = (): string => view()!.style.getPropertyValue("--kbcv-font-size");

  it("is the size chosen for the terminal until the reader picks one, and the readout goes back to it", async () => {
    act(() => void writeTermFont(16));
    await mountPanel();
    await openManual();
    expect([size(), tid("convview-font-size")!.textContent]).toEqual(["16px", "16 px"]);
    act(() => tid("convview-font-up")!.click());
    act(() => tid("convview-font-up")!.click());
    expect([size(), window.localStorage.getItem("kb-term-convview-font")]).toEqual(["18px", "18"]);
    act(() => tid("convview-font-size")!.click());
    expect([size(), window.localStorage.getItem("kb-term-convview-font")]).toEqual(["16px", null]);
  });

  it("stops at 28 px: the button says so and does nothing", async () => {
    window.localStorage.setItem("kb-term-convview-font", "28");
    await mountPanel();
    await openManual();
    expect(tid("convview-font-up")!.getAttribute("aria-disabled")).toBe("true");
    act(() => tid("convview-font-up")!.click());
    expect(size()).toBe("28px");
  });
});

describe("wheel and geometry", () => {
  it("a wheel over the strip is taken from xterm and forwarded to the view", async () => {
    await mountPanel();
    await openManual();
    const scroller = tid("convview-scroll")!;
    const before = scroller.scrollTop;
    const ev = new WheelEvent("wheel", { deltaY: 40, bubbles: true, cancelable: true });
    const reachedXterm = vi.fn();
    q(".xterm")!.addEventListener("wheel", reachedXterm);
    act(() => void q(".xterm-screen")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(true);
    expect(reachedXterm).not.toHaveBeenCalled();
    // The strip's delta lands on the view's scroller (jsdom keeps the assigned offset).
    expect(scroller.scrollTop).toBe(before + 40);
  });

  it("the terminal's scroll chords move the view, and are not the agent's", async () => {
    const term = await mountPanel();
    await openManual();
    const scroller = tid("convview-scroll")!;
    scroller.scrollTop = 5000;
    expect(term.keyHandler!(chord("PageUp"))).toBe(false);
    expect(scroller.scrollTop).toBeLessThan(5000);
    expect(term.keyHandler!(chord("Home"))).toBe(false);
    expect(scroller.scrollTop).toBe(0);
  });

  it("Ctrl and the wheel over the strip is the browser's zoom, and scrolls nothing", async () => {
    await mountPanel();
    await openManual();
    const scroller = tid("convview-scroll")!;
    const before = scroller.scrollTop;
    const ev = new WheelEvent("wheel", { deltaY: 40, ctrlKey: true, bubbles: true, cancelable: true });
    act(() => void q(".xterm-screen")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(false);
    expect(scroller.scrollTop).toBe(before);
  });

  it("while closed the wheel is left alone", async () => {
    await mountPanel();
    const ev = new WheelEvent("wheel", { deltaY: 40, bubbles: true, cancelable: true });
    act(() => void q(".xterm-screen")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(false);
  });

  it("the pin re-schedules scrollToBottom in a microtask when something scrolls the xterm while open", async () => {
    const term = await mountPanel();
    await openManual();
    term.scrollToBottom.mockClear();
    act(() => {
      term.viewportY = 120;
      term.fireScroll();
    });
    await settle(2);
    expect(term.scrollToBottom).toHaveBeenCalled();
  });

  /** The prompt box takes 28 of the 30 rows. */
  const tallPrompt = (term: Fake): void => {
    term.lines.set(term.baseY + RULE_ROW, `output ${RULE_ROW}`);
    term.lines.set(term.baseY + 2, "─".repeat(60));
    term.cursorY = 4;
  };
  const normalPrompt = (term: Fake): void => {
    term.lines.set(term.baseY + 2, "output 2");
    term.lines.set(term.baseY + RULE_ROW, "─".repeat(60));
    term.cursorY = RULE_ROW + 1;
  };
  const written = async (term: Fake): Promise<void> => {
    await act(async () => {
      term.fireWrite();
      await new Promise<void>((r) => window.requestAnimationFrame(() => r()));
    });
  };

  it("without room above the prompt it folds to its bar with a sentence, stays open, and comes back by itself", async () => {
    const term = await mountPanel();
    await openManual();
    const list = tid("convview-scroll")!;
    tallPrompt(term);
    await written(term);
    expect(view()!.hasAttribute("data-collapsed")).toBe(true);
    expect(tid("convview-collapsed")!.textContent).toBe(READER_NO_ROOM_TEXT);
    expect(tid("kb-term-bar-conversation")!.getAttribute("aria-pressed")).toBe("true");
    // The same list, mounted: it keeps its place.
    expect(tid("convview-scroll")).toBe(list);
    // The terminal scrolls by itself while only the bar shows.
    const ev = new WheelEvent("wheel", { deltaY: -40, bubbles: true, cancelable: true });
    act(() => void q(".xterm-screen")!.dispatchEvent(ev));
    expect(ev.defaultPrevented).toBe(false);
    normalPrompt(term);
    await written(term);
    expect(view()!.hasAttribute("data-collapsed")).toBe(false);
    expect(tid("convview-scroll")).toBe(list);
  });

  it("the same for a program on the alternate screen", async () => {
    const term = await mountPanel();
    await openManual();
    term.type = "alternate";
    await written(term);
    expect(tid("convview-collapsed")!.textContent).toBe(READER_ALT_SCREEN_TEXT);
    term.type = "normal";
    await written(term);
    expect(tid("convview-collapsed")).toBeNull();
  });

  describe("a full-screen omp, on the alternate screen itself", () => {
    beforeEach(() => {
      harness = "omp";
      rail = { ...rail, harness: "omp" };
      termRows = [{ id: "abcd1234", harness: "omp", cwd: "/w", cols: PROFILE.cols, rows: ROWS, grid_owner: null, renderer: "fullscreen" }];
    });

    it("the view opens whole over its prompt, and gives way to a tall one as on the normal screen", async () => {
      const term = await mountPanel();
      term.type = "alternate";
      await openManual();
      expect(tid("convview-collapsed")).toBeNull();
      expect(parseFloat(view()!.style.height)).toBe((ROWS - 11) * CELL);
      tallPrompt(term);
      await written(term);
      expect(tid("convview-collapsed")!.textContent).toBe(READER_NO_ROOM_TEXT);
    });

    it("Find says as it opens that it sees only the screen, and where the rest is", async () => {
      const term = await mountPanel();
      term.type = "alternate";
      await act(async () => tid("kb-term-find-toggle")!.click());
      expect(tid("kb-term-status")!.textContent).toBe(findScreenNote("omp"));
    });
  });

  it("no grid is fitted while it is collapsed in the pane, and the grid follows once when it comes back", async () => {
    window.localStorage.setItem("kb-term-convview-full", "0");
    const heard = vi.fn();
    const stop = onLayout(heard);
    try {
      const term = await mountPanel();
      await openManual();
      tallPrompt(term);
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(true);
      expect(heard).not.toHaveBeenCalled();
      const net = rigFetch();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      act(() => void window.dispatchEvent(new Event("resize")));
      await act(async () => void (await vi.advanceTimersByTimeAsync(2000)));
      vi.useRealTimers();
      expect(net.calls.filter((c) => /take-size/.test(c.url))).toEqual([]);
      normalPrompt(term);
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(false);
      expect(heard.mock.calls).toEqual([["reader", "abcd1234"]]);
      act(() => tid("convview-close")!.click());
      expect(heard).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
      stop();
    }
  });

  it("collapsed in the pane, the title bar's text size still works: the step is the reader's own click, not an automatic fit", async () => {
    window.localStorage.setItem("kb-term-convview-full", "0");
    try {
      const term = await mountPanel();
      await openManual();
      tallPrompt(term);
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(true);
      const up = (): HTMLButtonElement => tid("kb-term-bar-fontUp") as HTMLButtonElement;
      expect(up().disabled).toBe(false);
      expect((tid("kb-term-bar-fontDown") as HTMLButtonElement).disabled).toBe(false);
      const net = rigFetch();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      act(() => up().click());
      // The readout moves at once ...
      expect(up().title).toBe("Larger terminal text, now 15 px");
      await act(async () => void (await vi.advanceTimersByTimeAsync(400)));
      vi.useRealTimers();
      // ... and its one take goes out, though the automatic fit is held.
      expect(net.calls.filter((c) => /take-size/.test(c.url))).toHaveLength(1);
      expect(up().title).toBe("Larger terminal text, now 15 px");
    } finally {
      vi.useRealTimers();
      window.localStorage.removeItem("kb-term-font");
      __resetTermFont();
    }
  });

  describe("a grid taller than its pane", () => {
    /** The pane crops the 510 px screen to `h`. */
    const crop = (h: number): HTMLElement => {
      paneH = h;
      const box = q("[data-kb-term]")!;
      Object.defineProperty(box, "clientHeight", { configurable: true, get: () => paneH });
      Object.defineProperty(q(".xterm")!, "offsetHeight", { configurable: true, get: () => ROWS * CELL });
      return box;
    };

    it("stands at its bottom under the view; collapsed, the reader scrolls it to its first row", async () => {
      const term = await mountPanel();
      const box = crop(400);
      await openManual();
      expect(view()!.hasAttribute("data-collapsed")).toBe(false);
      expect(box.scrollTop).toBe(ROWS * CELL - 400);
      term.type = "alternate";
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(true);
      box.scrollTop = 0;
      act(() => void box.dispatchEvent(new Event("scroll")));
      await written(term);
      expect(box.scrollTop).toBe(0);
    });

    it("collapsed, each new size puts it at its bottom, and one that fits is shown whole", async () => {
      const term = await mountPanel();
      const box = crop(400);
      let gridH = ROWS * CELL;
      Object.defineProperty(q(".xterm")!, "offsetHeight", { configurable: true, get: () => gridH });
      await openManual();
      tallPrompt(term);
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(true);
      expect(box.scrollTop).toBe(110);
      // The bar takes its height from the terminal ...
      paneH = 360;
      await written(term);
      expect(box.scrollTop).toBe(150);
      // ... whose font is then fitted: the browser keeps the old offset while something in the host is still taller.
      gridH = 350;
      await written(term);
      expect(box.scrollTop).toBe(0);
      gridH = 380;
      await written(term);
      expect(box.scrollTop).toBe(20);
      // No new size: the offset is the reader's.
      box.scrollTop = 5;
      await written(term);
      expect(box.scrollTop).toBe(5);
    });

    it("a prompt that stands high is in sight when the view folds, and when it closes", async () => {
      const term = await mountPanel();
      const box = crop(400);
      for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, r < 4 || r > 6 ? "" : "─".repeat(60));
      term.lines.set(term.baseY + 5, "> ");
      term.cursorY = 5;
      await openManual();
      expect(view()!.hasAttribute("data-collapsed")).toBe(false);
      expect(box.scrollTop).toBe(110);
      paneH = 220;
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(true);
      expect(box.scrollTop).toBe(0);
      paneH = 400;
      await written(term);
      expect(view()!.hasAttribute("data-collapsed")).toBe(false);
      act(() => tid("convview-close")!.click());
      expect(box.scrollTop).toBe(0);
    });
  });

  it("empty rows under the prompt are the view's: the terminal moves down by them, follows output, and goes back when the view closes", async () => {
    const term = await mountPanel();
    for (let r = 0; r < ROWS; r += 1) term.lines.set(term.baseY + r, "");
    const draw = (at: number): void => {
      term.lines.set(term.baseY + at, "─".repeat(60));
      term.lines.set(term.baseY + at + 1, "> ");
      term.lines.set(term.baseY + at + 2, "─".repeat(60));
      term.cursorY = at + 1;
    };
    draw(4); // the last used row is 6: 23 empty ones
    await openManual();
    const xterm = q(".xterm")!;
    expect(xterm.style.transform).toBe(`translateY(${23 * CELL}px)`);
    expect(view()!.hasAttribute("data-collapsed")).toBe(false);
    term.lines.set(term.baseY + 4, "output");
    draw(10);
    await written(term);
    expect(xterm.style.transform).toBe(`translateY(${17 * CELL}px)`);
    act(() => tid("convview-close")!.click());
    expect(xterm.style.transform).toBe("");
  });
});

describe("open feedback", () => {
  it("opens when the read answers later; a second press before that calls it off", async () => {
    let answer = (): void => {};
    conversationLate = new Promise((r) => (answer = r));
    await mountPanel();
    await openByIcon();
    expect(conversationSids).toEqual(["s1"]);
    expect(view()).toBeNull();
    await openByIcon();
    answer();
    await settle(3);
    expect(view()).toBeNull();
    conversationLate = new Promise((r) => (answer = r));
    await openByIcon();
    answer();
    await settle(3);
    expect(view()).not.toBeNull();
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it.each([
    ["none", CONV_HINT_TEXT],
    ["fails", CONV_READ_FAILED_TEXT],
  ] as const)("a press asks again after an answer of %s: it says why, and opens once there is a conversation", async (kind, text) => {
    conversation = { kind };
    await mountPanel();
    for (const presses of [1, 2]) {
      await openManual();
      expect(conversationSids).toHaveLength(presses);
      expect(tid("kb-term-status")!.textContent).toBe(text);
      expect(view()).toBeNull();
    }
    // The status line said it: a toast would announce the same sentence a second time.
    expect(toastInfo).not.toHaveBeenCalled();
    conversation = { kind: "ok" };
    await openManual();
    expect(view()).not.toBeNull();
    // The held answer opens it at once from then on.
    await openManual();
    await openManual();
    expect(view()).not.toBeNull();
    expect(conversationSids).toHaveLength(3);
  });

  it("an answer that comes when the status line is scrolled out of sight is said in a toast, and only there", async () => {
    let answer = (): void => {};
    conversationLate = new Promise((r) => (answer = r));
    conversation = { kind: "none" };
    await mountPanel();
    await openByIcon();
    paneTop = -900;
    answer();
    await settle(3);
    expect(toastInfo.mock.calls).toEqual([[CONV_HINT_TEXT]]);
    expect(tid("kb-term-status")!.textContent).toBe("");
  });

  it("the not-available sentence clears itself after 8 s: no chip stays on the view", async () => {
    conversation = { kind: "none" };
    await mountPanel();
    const timers = vi.spyOn(window, "setTimeout");
    const clears = (): Array<() => void> => timers.mock.calls.filter((c) => c[1] === 8000).map((c) => c[0] as () => void);
    try {
      await openManual();
      expect(tid("kb-term-status")!.textContent).toBe(CONV_HINT_TEXT);
      // The whole sentence is also the element's title (the chip cuts a long one after three lines).
      expect(tid("kb-term-status")!.getAttribute("title")).toBe(CONV_HINT_TEXT);
      expect(clears()).toHaveLength(1);
      act(() => clears()[0]());
      expect(tid("kb-term-status")!.textContent).toBe("");
      expect(tid("kb-term-status")!.hasAttribute("title")).toBe(false);
    } finally {
      timers.mockRestore();
    }
  });

  it("the same for a terminal with no session at all (the sentence is said at the click)", async () => {
    rail = { termId: "abcd1234", harness: "claude", sid: "" };
    await mountPanel();
    const timers = vi.spyOn(window, "setTimeout");
    const clears = (): Array<() => void> => timers.mock.calls.filter((c) => c[1] === 8000).map((c) => c[0] as () => void);
    try {
      await openManual();
      expect(tid("kb-term-status")!.textContent).toBe(CONV_HINT_TEXT);
      // A second click says it again and restarts the clock: the newest timer is the one that clears it.
      const before = clears().length;
      await openManual();
      expect(clears().length).toBe(before + 1);
      act(() => clears()[clears().length - 1]());
      expect(tid("kb-term-status")!.textContent).toBe("");
    } finally {
      timers.mockRestore();
    }
  });

});

describe("the session is looked at", () => {
  /** The window loses the keyboard: the look ends. */
  async function lookAndLeave(): Promise<void> {
    __resetLooked();
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const clock = vi.spyOn(Date, "now");
    try {
      await mountPanel();
      await openManual();
      // Longer than passing through.
      clock.mockReturnValue(Date.now() + 5_000);
      focus.mockReturnValue(false);
      act(() => void window.dispatchEvent(new Event("blur")));
    } finally {
      clock.mockRestore();
      focus.mockRestore();
    }
  }

  it("with its conversation open at the end: the mark names the newest turn that shows", async () => {
    await lookAndLeave();
    // Turn 4 is a subagent's and is not in the list.
    expect(readMark("s1")?.turn).toBe("t-000000000003");
  });

  it("a session linked by its folder only is a guess and gets no mark", async () => {
    rail = { ...rail, presumed: true };
    await lookAndLeave();
    expect(readMark("s1")).toBeNull();
  });
});

describe("footer honesty", () => {
  const NOW_S = 1_700_000_000;

  it("stalled: no banner, no 'In progress', the rail's stalled wording", async () => {
    liveRows = [{ session_id: "s1", holder: "agent", state: "stalled", blocked: false, since_unix: NOW_S, last_line: "compiling" }];
    await mountPanel();
    await openManual();
    expect(tid("convview-banner")).toBeNull();
    const f = tid("convview-footer")!;
    expect(f.getAttribute("data-state")).toBe("stalled");
    expect(f.textContent).toBe("stalled? compiling");
    expect(f.textContent).not.toContain("In progress");
    expect(f.getAttribute("title")).toContain("well past any plausible single tool call");
  });

  it("presumed_ended: the capture freshness line like an idle session, no banner", async () => {
    liveRows = [{ session_id: "s1", holder: "agent", state: "presumed_ended", blocked: false, since_unix: NOW_S, last_line: "old line" }];
    await mountPanel();
    await openManual();
    expect(tid("convview-banner")).toBeNull();
    const f = tid("convview-footer")!;
    expect(f.getAttribute("data-state")).toBe("idle");
    expect(f.textContent).toContain("As of last capture");
    expect(f.textContent).toContain("Live capture may be off");
    expect(f.textContent).not.toContain("In progress");
  });
});
