// @vitest-environment jsdom
// CVVIEW - the Conversation view wired into the desktop panel, with the xterm
// engine, the session machine and the data hooks faked (the real engine's
// onScroll sequencing is the e2e spec's job). Real here: the panel, the trigger,
// the pin, the geometry math, the view and its DOM.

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
  lines: Map<number, string>;
  scrollCbs: Array<() => void>;
  keyHandler?: (ev: Record<string, unknown>) => boolean;
  onDataCb?: (d: string) => void;
  focus: ReturnType<typeof vi.fn>;
  scrollToBottom: ReturnType<typeof vi.fn>;
  fireScroll(): void;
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
    lines = new Map<number, string>();
    scrollCbs: Array<() => void> = [];
    keyHandler: ((ev: Record<string, unknown>) => boolean) | undefined;
    onDataCb: ((d: string) => void) | undefined;
    focus = vi.fn();
    clearTextureAtlas = vi.fn();
    scrollToBottom = vi.fn(() => {
      this.viewportY = this.baseY;
      this.fireScroll();
    });
    constructor(o: { cols: number; rows: number; fontSize: number; fontFamily: string }) {
      this.cols = o.cols;
      this.rows = o.rows;
      this.options = { fontSize: o.fontSize, fontFamily: o.fontFamily };
      terms.push(this as unknown as Fake);
    }
    get buffer() {
      // eslint-disable-next-line @typescript-eslint/no-this-alias
      const t = this;
      return {
        active: {
          type: "normal",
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
    onWriteParsed(): void {}
    onBell(): void {}
    onTitleChange(): void {}
    onCursorMove(): { dispose(): void } {
      return { dispose() {} };
    }
    onResize(): { dispose(): void } {
      return { dispose() {} };
    }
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
vi.mock("./session", () => ({
  TermSession: class {
    constructor(o: SessionOpts) {
      lastSession = o;
    }
    start(): void {}
    dispose(): void {}
    kick(): void {}
    sendInput(d: string): boolean {
      sendInputMock(d);
      return true;
    }
    block(): void {}
    setHidden(): void {}
    rejoinFull(): void {}
  },
}));

let liveRows: Array<Record<string, unknown>> = [];
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: liveRows, loading: false }) }));
let termRows: Array<Record<string, unknown>> = [];
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: termRows, isLoading: false }) }));
vi.mock("./cellProbe", () => ({ measureCellRatio: () => ({ cellW: 0.6, cellH: 1.32 }) }));
vi.mock("./fonts", async (orig) => ({
  ...(await orig<typeof import("./fonts")>()),
  fontGate: () => ({ ready: Promise.resolve(true), done: Promise.resolve() }),
}));
vi.mock("./theme", () => ({ readTheme: () => ({ background: "#111111" }) }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
const toastErr = vi.fn();
const toastInfo = vi.fn();
vi.mock("../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: (m: string) => toastInfo(m) } }));

// The conversation reads: eligibility and the turn windows.
const conversationSids: Array<string | undefined> = [];
let conversation: { kind: "ok" | "none" } = { kind: "ok" };
// CVMIN: while true the eligibility read has not answered yet.
let conversationLate = false;
const GEN = "1700000000-6";
vi.mock("../hooks/useConversation", () => ({
  useConversation: (sid: string | undefined) => {
    conversationSids.push(sid);
    if (!sid || conversationLate) return { data: undefined, isFetched: false };
    return {
      data: conversation.kind === "ok" ? { kind: "ok", kb: "k", conversation: { capture_gen: GEN } } : { kind: "none" },
      isFetched: true,
    };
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
// SUBAG: the strip's reads are isolated like the other conversation reads (its key builds on the
// faked useConversation module); these sessions have no subagents.
vi.mock("../hooks/useConvSubagents", () => ({ useConvSubagents: () => ({ cards: [], reader: null }) }));

import { TerminalPanel } from "./TerminalPanel";
import { TermRailContext } from "./rail/context";
import { clearConvPlaces } from "./convview/ConvView";
import { resetPrefsSnapshotForTests } from "./convview/convViewPrefs";
import { CONV_HINT_TEXT, CONV_NO_ROOM_TEXT } from "./convview/useConvViewPanel";
import { rigFetch, settle } from "./phone/driveTestkit";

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
let harness = "claude";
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
  window.localStorage.clear();
  resetPrefsSnapshotForTests();
  clearConvPlaces();
  terms.length = 0;
  lastSession = null;
  sendInputMock.mockReset();
  toastErr.mockReset();
  toastInfo.mockReset();
  conversationLate = false;
  conversationSids.length = 0;
  turnsEnabled = [];
  filesEnabled = [];
  conversation = { kind: "ok" };
  liveRows = [];
  termRows = [];
  harness = "claude";
  rail = { termId: "abcd1234", harness: "claude", sid: "s1" };
  seedTurns();
  rigFetch();
  origRect = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    const box = (top: number, height: number): DOMRect =>
      ({ top, height, bottom: top + height, left: 0, right: 800, width: 800, x: 0, y: top, toJSON() {} }) as DOMRect;
    if (this.classList.contains("xterm-screen")) return box(0, ROWS * CELL);
    if (this.classList.contains("kb-term__pane")) return box(0, 700);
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
  host?.remove();
  host = root = null;
  Element.prototype.getBoundingClientRect = origRect;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientHeight;
  vi.unstubAllGlobals();
  window.getSelection()?.removeAllRanges();
});

const tree = () => (
  <QueryClientProvider client={new QueryClient()}>
    <TermRailContext.Provider value={rail}>
      <TerminalPanel termId="abcd1234" sid="s1" harness={harness} />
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
  // Let every scroll listener (the trigger's last-seen position above all) see the live bottom.
  act(() => term.fireScroll());
  return term;
}

async function rerender(): Promise<void> {
  act(() => root!.render(tree()));
  await settle(2);
}

const q = (sel: string): HTMLElement | null => host!.querySelector<HTMLElement>(sel);
const view = (): HTMLElement | null => q("[data-kb-convview]");
const tid = (id: string): HTMLElement | null => q(`[data-testid="${id}"]`);

// DK-TERM-A: Conversation and Raw terminal are rows of the More menu (a popover that closes after each press).
async function openManual(): Promise<void> {
  act(() => tid("kb-term-more")!.click());
  act(() => tid("kb-term-conversation")!.click());
  await settle(3);
}

function wheelUp(target: Element, deltaY = -120): void {
  target.dispatchEvent(new WheelEvent("wheel", { deltaY, bubbles: true, cancelable: true }));
}

// ------------------------------------------------------------------ tests

describe("open and close", () => {
  it("is not rendered at all while closed, and More > Conversation opens it", async () => {
    await mountPanel();
    expect(view()).toBeNull();
    await openManual();
    expect(view()).not.toBeNull();
    expect(view()!.getAttribute("role")).toBe("region");
    expect(view()!.hasAttribute("data-kb-wheel-own")).toBe(true);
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

  it("Back to live closes it and hands the keyboard back to the terminal", async () => {
    const term = await mountPanel();
    await openManual();
    term.focus.mockClear();
    act(() => tid("convview-back")!.click());
    expect(view()).toBeNull();
    expect(term.focus).toHaveBeenCalled();
  });

  it("Esc on the terminal closes it AND is not consumed: it still reaches xterm and the agent", async () => {
    const term = await mountPanel();
    await openManual();
    const hostEl = q("[data-kb-term]")!;
    const seenByXterm = vi.fn((e: Event) => {
      // Stands in for xterm's own key handling, which turns Esc into onData.
      if ((e as KeyboardEvent).key === "Escape") term.onDataCb?.("\u001b");
    });
    hostEl.addEventListener("keydown", seenByXterm);
    const ev = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => void hostEl.dispatchEvent(ev));
    expect(view()).toBeNull();
    expect(ev.defaultPrevented).toBe(false);
    expect(seenByXterm).toHaveBeenCalled();
    expect(sendInputMock).toHaveBeenCalledWith("\u001b");
  });

  it('a bare "\\r" closes it, a pasted "a\\r" does not', async () => {
    const term = await mountPanel();
    await openManual();
    act(() => term.onDataCb!("a\r"));
    expect(view()).not.toBeNull();
    expect(sendInputMock).toHaveBeenCalledWith("a\r");
    act(() => term.onDataCb!("\r"));
    expect(view()).toBeNull();
  });

  it("the terminal Find bar starting closes it", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("kb-term-find-toggle")!.click());
    expect(view()).toBeNull();
  });

  it("a live row going blocked closes it (the NeedsYouBanner is the explanation); a manual open while blocked stays", async () => {
    await mountPanel();
    await openManual();
    liveRows = [{ session_id: "s1", holder: "agent", state: "working", blocked: true, since_unix: 1_700_000_100 }];
    await rerender();
    expect(view()).toBeNull();
    await openManual();
    expect(view()).not.toBeNull();
    expect(tid("convview-footer")!.textContent).toBe("Claude is waiting for you in the terminal");
  });

  it("Raw terminal on closes it; the manual Conversation entry still works while Raw is on", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("kb-term-more")!.click());
    act(() => tid("kb-term-raw")!.click());
    expect(view()).toBeNull();
    act(() => tid("kb-term-more")!.click());
    expect(tid("kb-term-raw")!.getAttribute("aria-checked")).toBe("true");
    act(() => tid("kb-term-more")!.click());
    await openManual();
    expect(view()).not.toBeNull();
  });

  it("Raw scrollback closes it", async () => {
    await mountPanel();
    await openManual();
    act(() => tid("convview-raw-scrollback")!.click());
    expect(view()).toBeNull();
  });
});

describe("auto-open", () => {
  async function scrollUpGesture(term: Fake, to: number): Promise<void> {
    const target = q("[data-kb-term]")!;
    // Back at the live bottom first, so every gesture starts from the same place.
    act(() => {
      term.viewportY = term.baseY;
      term.fireScroll();
    });
    act(() => wheelUp(target));
    act(() => {
      term.viewportY = to;
      term.fireScroll();
    });
    await settle(3);
  }

  it("reads nothing before the first scroll intent, then reads the conversation and opens on a long scroll up, pinning the xterm", async () => {
    const term = await mountPanel();
    expect(conversationSids.every((s) => s === undefined)).toBe(true);
    expect(view()).toBeNull();
    await scrollUpGesture(term, 150);
    expect(conversationSids).toContain("s1");
    expect(view()).not.toBeNull();
    expect(term.scrollToBottom).toHaveBeenCalled();
    expect(term.viewportY).toBe(term.baseY);
  });

  it("one notch (fewer lines than the threshold) never opens", async () => {
    const term = await mountPanel();
    await scrollUpGesture(term, 195);
    expect(view()).toBeNull();
  });

  it("Raw terminal on for this terminal turns auto-open (and the eligibility read) off", async () => {
    window.localStorage.setItem("kb-term-convview-raw", JSON.stringify({ abcd1234: true }));
    const term = await mountPanel();
    await scrollUpGesture(term, 100);
    expect(view()).toBeNull();
    expect(conversationSids.every((s) => s === undefined)).toBe(true);
  });

  it("never auto-opens for a harness without the convAutoOpen capability", async () => {
    harness = "codex";
    const term = await mountPanel();
    await scrollUpGesture(term, 100);
    await scrollUpGesture(term, 100);
    expect(view()).toBeNull();
    expect(conversationSids.every((s) => s === undefined)).toBe(true);
  });

  it("FSR2: a full-screen Claude never auto-opens the view and starts no eligibility read", async () => {
    // A whole enough row for the header's join (it reads the cwd, the harness and the pane state).
    termRows = [{ id: "abcd1234", harness: "claude", cwd: "/w/proj", started_unix: 0, pane_dead: false, renderer: "fullscreen" }];
    const term = await mountPanel();
    await scrollUpGesture(term, 100);
    await scrollUpGesture(term, 100);
    expect(view()).toBeNull();
    expect(conversationSids.every((s) => s === undefined)).toBe(true);
  });

  it("a 404 conversation keeps plain scrolling and says so ONCE per browser", async () => {
    conversation = { kind: "none" };
    const term = await mountPanel();
    await scrollUpGesture(term, 100);
    await scrollUpGesture(term, 100);
    expect(view()).toBeNull();
    expect(tid("kb-term-status")!.textContent).toContain("not available yet");
    expect(window.localStorage.getItem("kb-term-convview-hint-seen")).toBe("true");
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
    expect(f.textContent).toContain("As of last capture");
    expect(f.textContent).toContain("Live capture may be off");
  });

  it("stale (human-held, capture older than the turn's end by > 120 s): warning-styled; auto-open is off, manual still opens", async () => {
    liveRows = [{ session_id: "s1", holder: "human", state: "waiting", blocked: false, since_unix: NOW_S + 300 }];
    const term = await mountPanel();
    // Auto-open: refused while stale.
    act(() => wheelUp(q("[data-kb-term]")!));
    act(() => {
      term.viewportY = 100;
      term.fireScroll();
    });
    await settle(3);
    act(() => {
      term.viewportY = 200;
      term.fireScroll();
    });
    act(() => wheelUp(q("[data-kb-term]")!));
    act(() => {
      term.viewportY = 100;
      term.fireScroll();
    });
    await settle(3);
    expect(view()).toBeNull();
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

  it("without a selection in the view Ctrl+C is left to the terminal (^C)", async () => {
    const term = await mountPanel();
    await openManual();
    window.getSelection()!.removeAllRanges();
    const handled = term.keyHandler!({ type: "keydown", key: "c", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false, preventDefault: vi.fn() });
    expect(handled).toBe(true);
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

  it("closes (raw scrolling) when the prompt box leaves less than the minimum view", async () => {
    const term = await mountPanel();
    await openManual();
    expect(view()).not.toBeNull();
    // A box that needs 26 of 30 rows: floor > rows - 4.
    term.lines.set(term.baseY + RULE_ROW, `output ${RULE_ROW}`);
    term.lines.set(term.baseY + 3, "─".repeat(60));
    term.cursorY = 5;
    // Re-measure via a strip drag (a pref change recomputes).
    window.localStorage.setItem("kb-term-convview-strip", "6");
    window.dispatchEvent(new StorageEvent("storage", { key: "kb-term-convview-strip" }));
    await settle(3);
    expect(view()).toBeNull();
  });
});

describe("CVMIN cold first open", () => {
  const wheelAndScroll = async (term: Fake, to: number): Promise<void> => {
    act(() => wheelUp(q("[data-kb-term]")!));
    act(() => {
      term.viewportY = to;
      term.fireScroll();
    });
    // The gesture continues (a deferral needs more than one notch).
    act(() => wheelUp(q("[data-kb-term]")!));
    await settle(3);
  };
  const xtermEl = (term: Fake): HTMLElement => (term as unknown as { element: HTMLElement }).element;

  it("ONE scroll gesture opens the view when the eligibility answer lands later, with no fetch before the scroll", async () => {
    conversationLate = true;
    const term = await mountPanel();
    expect(conversationSids.every((s) => s === undefined)).toBe(true);
    await wheelAndScroll(term, 150);
    expect(conversationSids).toContain("s1"); // the scroll started the read
    expect(view()).toBeNull(); // not answered yet
    conversationLate = false;
    await rerender(); // the answer lands; no second wheel
    expect(view()).not.toBeNull();
    expect(term.viewportY).toBe(term.baseY);
  });

  it("a key typed into the terminal before the answer cancels the open", async () => {
    conversationLate = true;
    const term = await mountPanel();
    await wheelAndScroll(term, 150);
    act(() => xtermEl(term).dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true, cancelable: true })));
    conversationLate = false;
    await rerender();
    expect(view()).toBeNull();
  });

  it("scrolling back to the bottom before the answer cancels the open", async () => {
    conversationLate = true;
    const term = await mountPanel();
    await wheelAndScroll(term, 150);
    act(() => {
      term.viewportY = term.baseY;
      term.fireScroll();
    });
    conversationLate = false;
    await rerender();
    expect(view()).toBeNull();
  });
});

describe("CVMIN manual open feedback", () => {
  it("says so when the prompt box leaves no room (the view stays closed)", async () => {
    window.localStorage.setItem("kb-term-convview-strip", "6");
    const term = await mountPanel();
    term.lines.set(term.baseY + RULE_ROW, `output ${RULE_ROW}`);
    term.lines.set(term.baseY + 3, "─".repeat(60));
    term.cursorY = 5;
    await openManual();
    expect(view()).toBeNull();
    expect(toastInfo).toHaveBeenCalledWith(CONV_NO_ROOM_TEXT);
    expect(CONV_NO_ROOM_TEXT).toBe("Not enough room above the prompt for the conversation view");
  });

  it("says the not-available hint on every click even when the once-per-browser caption was seen", async () => {
    conversation = { kind: "none" };
    window.localStorage.setItem("kb-term-convview-hint-seen", "true");
    await mountPanel();
    await openManual();
    expect(toastInfo).toHaveBeenCalledWith(CONV_HINT_TEXT);
    toastInfo.mockClear();
    await openManual();
    expect(toastInfo).toHaveBeenCalledWith(CONV_HINT_TEXT);
    expect(view()).toBeNull();
  });

  it("the not-available sentence of a manual open clears itself after 8 s: no chip stays on the view", async () => {
    conversation = { kind: "none" };
    window.localStorage.setItem("kb-term-convview-hint-seen", "true");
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

  it("a successful manual open gives no toast; an auto-open decline stays silent", async () => {
    await mountPanel();
    await openManual();
    expect(view()).not.toBeNull();
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("auto-open declined (no conversation) shows a status caption only, never a toast", async () => {
    conversation = { kind: "none" };
    const term = await mountPanel();
    act(() => wheelUp(q("[data-kb-term]")!));
    act(() => {
      term.viewportY = 100;
      term.fireScroll();
    });
    await settle(3);
    expect(view()).toBeNull();
    expect(toastInfo).not.toHaveBeenCalled();
  });
});

describe("CVMIN footer honesty", () => {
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
