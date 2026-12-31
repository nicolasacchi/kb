// @vitest-environment jsdom
// A terminal that stays open while the reader looks at another one: the panel, the engine, the pool and
// the session machine are the real ones; only xterm, the picture layer and the WebSocket are faked.

import { StrictMode, act, type ReactElement } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface FakeTerm {
  cols: number;
  rows: number;
  options: Record<string, unknown>;
  element: HTMLElement;
  selection: string;
  buf: { type: string; viewportY: number; baseY: number };
  /** The program asked for focus reports. */
  reports: boolean;
  /** What the rows read, from the top; none = empty rows. */
  lines: string[];
  select: ReturnType<typeof vi.fn>;
  /** The program sent a control sequence with this final byte (and prefix). */
  sequence(final: string, params: number[], prefix?: string): void;
  typed(data: string): void;
  scrolled(): void;
  resize: ReturnType<typeof vi.fn>;
  reset: ReturnType<typeof vi.fn>;
  focus: ReturnType<typeof vi.fn>;
  blur: ReturnType<typeof vi.fn>;
  dispose: ReturnType<typeof vi.fn>;
  scrollToLine: ReturnType<typeof vi.fn>;
}
const terms: FakeTerm[] = [];

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols: number;
    rows: number;
    options: Record<string, unknown>;
    element: HTMLElement | undefined;
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    private hooks: Array<{ prefix?: string; final: string; run: (params: number[]) => boolean }> = [];
    private hook = (id: { prefix?: string; final: string }, run: (params: number[]) => boolean) => {
      this.hooks.push({ ...id, run });
      return { dispose() {} };
    };
    parser = { registerOscHandler: () => ({ dispose() {} }), registerCsiHandler: this.hook, registerEscHandler: this.hook };
    selection = "";
    reports = false;
    lines: string[] = [];
    select = vi.fn();
    buf = { type: "normal", viewportY: 0, baseY: 0 };
    private dataCb: (d: string) => void = () => {};
    private scrollCbs = new Set<() => void>();
    constructor(o: { cols: number; rows: number }) {
      this.cols = o.cols;
      this.rows = o.rows;
      this.options = { ...o };
      terms.push(this as unknown as FakeTerm);
    }
    get buffer() {
      return {
        active: {
          ...this.buf,
          length: this.lines.length > 0 ? this.lines.length : this.buf.baseY + this.rows,
          getLine: (y: number) => {
            const text = this.lines[y];
            return text === undefined ? undefined : { translateToString: () => text, isWrapped: false };
          },
        },
        normal: { length: this.buf.baseY + this.rows },
      };
    }
    sequence(final: string, params: number[], prefix?: string): void {
      for (const h of this.hooks) if (h.final === final && h.prefix === prefix) h.run(params);
    }
    typed(data: string): void {
      this.dataCb(data);
    }
    scrolled(): void {
      for (const cb of [...this.scrollCbs]) cb();
    }
    open(host: HTMLElement): void {
      const el = document.createElement("div");
      el.className = "xterm";
      const input = document.createElement("textarea");
      input.className = "xterm-helper-textarea";
      input.addEventListener("focus", () => {
        if (this.reports) this.dataCb("\u001b[I");
      });
      el.appendChild(input);
      host.appendChild(el);
      this.element = el;
    }
    onData(cb: (d: string) => void): void {
      this.dataCb = cb;
    }
    onScroll(cb: () => void): { dispose(): void } {
      this.scrollCbs.add(cb);
      return { dispose: () => void this.scrollCbs.delete(cb) };
    }
    onWriteParsed(): void {}
    onBinary(): void {}
    onBell(): void {}
    onTitleChange(): void {}
    loadAddon(): void {}
    attachCustomKeyEventHandler(): void {}
    registerLinkProvider(): void {}
    hasSelection(): boolean {
      return this.selection !== "";
    }
    write(_d: unknown, done?: () => void): void {
      done?.();
    }
    resize = vi.fn((cols: number, rows: number): void => {
      this.cols = cols;
      this.rows = rows;
    });
    reset = vi.fn();
    blur = vi.fn();
    focus = vi.fn(() => this.element?.querySelector("textarea")?.focus({ preventScroll: true }));
    scrollToLine = vi.fn();
    dispose = vi.fn(() => this.element?.remove());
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
    onReset() {},
    setTheme() {},
    media: {},
  }),
}));
vi.mock("../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: [], loading: false }),
}));
vi.mock("./useIdLinkGate", () => ({ useIdLinkDispatch: () => false }));
const list = vi.hoisted(() => ({ terms: [] as unknown[] }));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: list.terms, isLoading: false }), isHeldTerm: () => false }));
vi.mock("./cellProbe", () => ({ measureCellRatio: () => ({ cellW: 0.6, cellH: 1.32 }) }));
vi.mock("./fonts", async (orig) => ({
  ...(await orig<typeof import("./fonts")>()),
  fontGate: () => ({ ready: Promise.resolve(true), done: Promise.resolve() }),
}));
vi.mock("./theme", () => ({ readTheme: () => ({ background: "#111111" }) }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
vi.mock("../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
const tickets = vi.hoisted(() => ({ minted: [] as string[] }));
vi.mock("./ticketStash", () => {
  const mint = async (id: string) => {
    tickets.minted.push(id);
    return { ticket: `ticket-${tickets.minted.length}` };
  };
  return { premintTicket: () => {}, mintOrTake: mint, mintAhead: (id: string) => () => mint(id) };
});

import { TermEngine, type EngineView } from "./engine";
import { COMING_MS, POOL_LIMITS, clearPool, openTerminals, prepareTerminal } from "./enginePool";
import { askFocus, dropFocusIntent } from "./focusIntent";
import { tap } from "./focusTestKit";
import { toast } from "../lib/toast";
import { inLine } from "./inputLine";
import { TerminalPanel } from "./TerminalPanel";
import { rigFetch, settle, type FetchRig } from "./phone/driveTestkit";

class FakeWs {
  static all: FakeWs[] = [];
  binaryType = "";
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  onclose: ((ev: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  sent: string[] = [];
  closed: number[] = [];
  constructor(readonly url: string) {
    FakeWs.all.push(this);
  }
  send(d: string): void {
    this.sent.push(d);
  }
  close(code: number): void {
    this.closed.push(code);
  }
  says(...frames: Array<Record<string, unknown>>): void {
    act(() => {
      for (const f of frames) this.onmessage?.({ data: JSON.stringify(f) });
    });
  }
  drops(code: number): void {
    act(() => this.onclose?.({ code, reason: "" }));
  }
  get query(): URLSearchParams {
    return new URL(this.url).searchParams;
  }
}

const HELLO = { t: "hello", proto: "kb-term/1", session: "s1", epoch: "E1", harness: "omp", bound_sid: null, viewer: "ws-1" };
const PROFILE = {
  t: "profile", xterm: "", serialize: "", width: "", image: "", cols: 100, rows: 30, scrollback: 50_000,
  scroll_on_erase_in_display: true, cell_px_w: 8, cell_px_h: 17, theme: null,
};
/** A full join of a terminal whose stream stands at 100. */
const JOIN = [HELLO, PROFILE, { t: "seed", offset: 100, len: 0 }];

let host: HTMLElement;
let root: Root;
let client: QueryClient;
let rig: FetchRig;
const writeText = vi.fn(async () => {});

beforeEach(() => {
  clearPool();
  vi.useFakeTimers();
  terms.length = 0;
  FakeWs.all = [];
  list.terms = [];
  tickets.minted = [];
  writeText.mockClear();
  vi.stubGlobal("WebSocket", FakeWs);
  vi.stubGlobal("ResizeObserver", class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  });
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  rig = rigFetch();
  client = new QueryClient();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  dropFocusIntent();
  clearPool();
  host.remove();
  delete (navigator as unknown as Record<string, unknown>).clipboard;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const panel = (id: string, onClose?: (byFinger?: boolean) => void): ReactElement => (
  <QueryClientProvider client={client}>
    <TerminalPanel key={id} termId={id} sid="" harness="omp" onClose={onClose} />
  </QueryClientProvider>
);
/** The page shows this terminal now (another key, so another panel, as on the terminal page). */
async function look(id: string, onClose?: (byFinger?: boolean) => void): Promise<void> {
  act(() => root.render(panel(id, onClose)));
  await settle();
}
/** The first look at a terminal: opened and seeded. */
async function openNew(id: string): Promise<{ term: FakeTerm; ws: FakeWs }> {
  await look(id);
  const ws = FakeWs.all[FakeWs.all.length - 1];
  ws.says(...JOIN);
  await settle();
  return { term: terms[terms.length - 1], ws };
}
async function pass(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
const box = (): HTMLElement => host.querySelector<HTMLElement>("[data-kb-term]")!;
const overlay = (): string | null => host.querySelector<HTMLElement>('[data-testid="kb-term-overlay"]')?.dataset.overlay ?? null;

const heldText = (): string | null => host.querySelector('[data-testid="kb-term-held-text"]')?.textContent ?? null;
const heldButton = (which: "send" | "discard"): HTMLButtonElement => host.querySelector<HTMLButtonElement>(`[data-testid="kb-term-held-${which}"]`)!;

describe("typed while the connection is away", () => {
  /** Live for a while, then cut. */
  async function cut(id = "aaaa"): Promise<{ term: FakeTerm; ws: FakeWs }> {
    const t = await openNew(id);
    await pass(10_000);
    t.ws.drops(1006);
    return t;
  }
  const type = (term: FakeTerm, ...keys: string[]): void => act(() => keys.forEach((k) => term.typed(k)));
  async function back(): Promise<FakeWs> {
    await pass(2_000);
    const ws = FakeWs.all[FakeWs.all.length - 1];
    ws.says(HELLO);
    await settle();
    return ws;
  }

  it("a key tries at once, and the text waits: only Send puts it in the prompt, without Enter", async () => {
    const { term } = await cut();
    expect(FakeWs.all).toHaveLength(1);
    type(term, "l", "s", "\u001b[A", "\u0003", "\r");
    await settle();
    expect(tickets.minted).toHaveLength(2);
    expect(heldText()).toBe("ls ");
    expect(heldButton("send").getAttribute("aria-disabled")).toBe("true");
    act(() => heldButton("send").click());
    const ws = await back();
    await pass(10_000);
    expect(ws.sent).toEqual([]);
    expect(heldText()).toBe("ls ");
    expect(heldButton("send").getAttribute("aria-disabled")).toBe("false");
    act(() => heldButton("send").click());
    expect(ws.sent).toEqual(['{"t":"input","data":"ls "}']);
    expect(heldText()).toBeNull();
    // Live: keys go as ever.
    type(term, "x");
    expect(ws.sent).toHaveLength(2);
    expect(heldText()).toBeNull();
  });

  it("a key that is kept is not called dropped, also when it was refused first (the phone)", async () => {
    const { term } = await cut();
    const said = (): string => host.querySelector('[data-testid="kb-term-caption"]')?.textContent ?? "";
    type(term, "\u001b[A");
    expect(said()).toContain("input dropped");
    type(term, "l");
    expect(heldText()).toBe("l");
    expect(said()).not.toContain("input dropped");
  });

  it("Discard sends nothing, and neither the box nor its buttons take the focus", async () => {
    const { term } = await cut();
    act(() => term.element.querySelector("textarea")!.focus());
    const typing = document.activeElement;
    type(term, "x");
    expect(document.activeElement).toBe(typing);
    const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    heldButton("discard").dispatchEvent(press);
    expect(press.defaultPrevented).toBe(true);
    act(() => heldButton("discard").click());
    expect(heldText()).toBeNull();
    expect((await back()).sent).toEqual([]);
  });

  it("belongs to its terminal: not shown on another one, there again on the way back", async () => {
    const { term } = await cut();
    type(term, "one");
    await openNew("bbbb");
    expect(heldText()).toBeNull();
    await look("aaaa");
    expect(heldText()).toBe("one");
  });

  it("a link that is frozen but never closed keeps nothing: those keys are on their way", async () => {
    const { term, ws } = await openNew("aaaa");
    await pass(60_000);
    type(term, "x");
    expect(ws.sent).toContain('{"t":"input","data":"x"}');
    expect(heldText()).toBeNull();
  });

  it("the countdown is not said aloud", async () => {
    await cut();
    const said = (): string | null | undefined => host.querySelector('[data-testid="kb-term-announce"]')?.textContent;
    const first = said();
    await pass(6_000);
    expect(said()).toBe(first);
    expect(first).not.toMatch(/\d/);
  });

  it("a press on the terminal tries at once", async () => {
    await cut();
    act(() => void box().dispatchEvent(new MouseEvent("pointerdown", { bubbles: true })));
    await settle();
    expect(tickets.minted).toHaveLength(2);
  });
});

describe("away and back", () => {
  it("the same Terminal comes back at the same place, with its selection, over the same connection", async () => {
    const a = await openNew("aaaa");
    a.term.buf = { type: "normal", viewportY: 7, baseY: 50 };
    act(() => a.term.scrolled());
    a.term.selection = "picked";
    await openNew("bbbb");
    expect(a.term.element.closest("[data-kb-term-parking]")).not.toBeNull();
    expect(box().contains(a.term.element)).toBe(false);
    expect(FakeWs.all).toHaveLength(2);

    // Not even the first render speaks of a connection.
    act(() => root.render(panel("aaaa")));
    expect(overlay()).toBeNull();
    expect(box().dataset.kbTermPhase).toBe("live");
    await settle();
    expect(terms).toHaveLength(2);
    expect(box().contains(a.term.element)).toBe(true);
    expect(a.term.buf).toEqual({ type: "normal", viewportY: 7, baseY: 50 });
    expect(a.term.selection).toBe("picked");
    expect(a.term.reset).toHaveBeenCalledTimes(1);
    expect(box().dataset.kbTermResets).toBe("1");
    expect(host.querySelector('[data-testid="kb-term-jump"]')).not.toBeNull();
    expect(FakeWs.all).toHaveLength(2);
    expect(a.ws.closed).toEqual([]);
  });

  it("after its minute it sleeps; shown again it resumes from its place, and says nothing for 300 ms", async () => {
    const a = await openNew("aaaa");
    await openNew("bbbb");
    await pass(POOL_LIMITS.desktop.sleepAfterMs);
    expect(a.ws.closed).toEqual([1000]);
    expect(openTerminals()).toEqual([
      { id: "aaaa", shown: false, asleep: true },
      { id: "bbbb", shown: true, asleep: false },
    ]);

    await look("aaaa");
    expect(tickets.minted).toEqual(["aaaa", "bbbb", "aaaa"]);
    const ws = FakeWs.all[2];
    expect(ws.query.get("from")).toBe("100");
    expect(ws.query.get("epoch")).toBe("E1");
    expect(box().contains(a.term.element)).toBe(true);
    expect(overlay()).toBeNull();
    // Keys typed before it is live never go by themselves.
    act(() => a.term.typed("x"));
    ws.says(HELLO);
    expect(overlay()).toBeNull();
    expect(heldText()).toBe("x");
    expect(ws.sent).toEqual([]);
    expect(a.term.reset).toHaveBeenCalledTimes(1);
    expect(terms).toHaveLength(2);
  });

  it("a return that takes longer than that does say so", async () => {
    await openNew("aaaa");
    await openNew("bbbb");
    await pass(POOL_LIMITS.desktop.sleepAfterMs);
    await look("aaaa");
    await pass(299);
    expect(overlay()).toBeNull();
    await pass(1);
    expect(overlay()).toBe("reconnecting");
    FakeWs.all[2].says(HELLO);
    expect(overlay()).toBeNull();
  });

  it("woken by the press that opens it, it is still connecting when its panel comes: that is not told either", async () => {
    await openNew("aaaa");
    await openNew("bbbb");
    await pass(POOL_LIMITS.desktop.sleepAfterMs);
    act(() => prepareTerminal("aaaa"));
    await settle();
    expect(FakeWs.all).toHaveLength(3);
    await look("aaaa");
    expect(FakeWs.all).toHaveLength(3);
    expect(overlay()).toBeNull();
    FakeWs.all[2].says(HELLO);
    // The first render counts too: had it said "Reconnecting", this would be "Reconnected" now.
    expect(host.querySelector('[data-testid="kb-term-announce"]')?.textContent).toBe("");
  });

  it("letters xterm could not measure out of sight are measured again once the terminal is in the page", async () => {
    const a = await openNew("aaaa");
    a.term.element.appendChild(document.createElement("div")).className = "xterm-rows";
    const inBox: boolean[] = [];
    let own: unknown = "()";
    Object.defineProperty(a.term.options, "wordSeparator", {
      configurable: true,
      get: () => own,
      set: (v: unknown) => {
        own = v;
        inBox.push(box().contains(a.term.element));
      },
    });
    await openNew("bbbb");
    expect(inBox).toEqual([]);
    await look("aaaa");
    // Changed and put back: two option changes, both where the letters have a size.
    expect(inBox).toEqual([true, true]);
    expect(own).toBe("()");
  });

  it("a server restart brings back only the terminal on screen", async () => {
    const a = await openNew("aaaa");
    const b = await openNew("bbbb");
    a.ws.drops(1012);
    b.ws.drops(1012);
    await pass(2_000);
    expect(tickets.minted).toEqual(["aaaa", "bbbb", "bbbb"]);
    expect(openTerminals()[0]).toEqual({ id: "aaaa", shown: false, asleep: true });
  });

  it("a tap that can park is told to stop sending, and to go on when the terminal is shown", async () => {
    await look("aaaa");
    const ws = FakeWs.all[0];
    ws.says({ ...HELLO, park: true }, PROFILE, { t: "seed", offset: 100, len: 0, mseq: 4 });
    await openNew("bbbb");
    expect(ws.sent).toEqual(['{"t":"park"}']);
    await pass(POOL_LIMITS.desktop.sleepAfterMs * 5);
    expect(ws.closed).toEqual([]);
    await look("aaaa");
    expect(ws.sent.slice(0, 2)).toEqual(['{"t":"park"}', '{"t":"unpark"}']);
    expect(FakeWs.all).toHaveLength(2);

    // It answered with the current screen alone: the older history is fetched when the reader gets to its end.
    const term = terms[0];
    ws.says({ t: "resize", seq: 0, offset: 900, cols: 100, rows: 30 }, { t: "seed", offset: 900, len: 0, mseq: 6, partial: true });
    await settle();
    term.buf = { type: "normal", viewportY: 3, baseY: 2_000 };
    act(() => term.scrolled());
    expect(ws.closed).toEqual([]);
    term.buf = { type: "normal", viewportY: 0, baseY: 2_000 };
    act(() => term.scrolled());
    await settle();
    expect(ws.closed).toEqual([1000]);
    const full = FakeWs.all[2];
    expect(full.query.has("from")).toBe(false);
    term.buf = { type: "normal", viewportY: 9_000, baseY: 9_000 };
    full.says({ ...HELLO, park: true }, PROFILE, { t: "seed", offset: 900, len: 0, mseq: 6 });
    await settle();
    expect(term.scrollToLine).toHaveBeenCalledWith(7_000);
  });
});

describe("the press that opens a terminal whose tap is silent", () => {
  const PARK = '{"t":"park"}';
  const UNPARK = '{"t":"unpark"}';
  async function openQuiet(id: string): Promise<FakeWs> {
    await look(id);
    const ws = FakeWs.all[FakeWs.all.length - 1];
    ws.says({ ...HELLO, park: true }, PROFILE, { t: "seed", offset: 100, len: 0, mseq: 4 });
    await settle();
    return ws;
  }

  it("asks for the missed output before the page changes, and a whole switch asks once", async () => {
    const a = await openQuiet("aaaa");
    const b = await openQuiet("bbbb");
    expect(a.sent).toEqual([PARK]);
    act(() => prepareTerminal("aaaa"));
    // Nothing has rendered yet: the other terminal is still the one in the page.
    expect(box().contains(terms[1].element)).toBe(true);
    expect(a.sent).toEqual([PARK, UNPARK]);
    await look("aaaa");
    await pass(COMING_MS * 2);
    expect(a.sent).toEqual([PARK, UNPARK]);
    expect(b.sent).toEqual([PARK]);
    expect(tickets.minted).toEqual(["aaaa", "bbbb"]);
    expect(FakeWs.all).toHaveLength(2);
  });

  it("without a switch it is silent again soon, and its socket stays open as long as before", async () => {
    const a = await openQuiet("aaaa");
    await openQuiet("bbbb");
    act(() => prepareTerminal("aaaa"));
    await pass(COMING_MS);
    expect(a.sent).toEqual([PARK, UNPARK, PARK]);
    await pass(POOL_LIMITS.desktop.sleepAfterMs * 5);
    expect(a.closed).toEqual([]);
    expect(openTerminals()[0]).toEqual({ id: "aaaa", shown: false, asleep: false });
  });

  function viewIn(more: Partial<EngineView>): EngineView {
    const el = document.createElement("div");
    return {
      host: () => el,
      refit: () => {},
      refitPending: () => {},
      offset: () => {},
      refreshTerms: () => {},
      openPicture: () => {},
      bell: () => {},
      idLinks: () => ({ dispatchEnabled: false, boundSid: undefined }),
      agentKeys: () => ({}),
      covered: () => false,
      coveredTo: () => null,
      moveReader: () => {},
      pickedInReader: () => false,
      ...more,
    };
  }
  /** Seen once over this tap, then left. */
  async function left(view: EngineView, hello: Record<string, unknown>): Promise<TermEngine> {
    const engine = new TermEngine("aaaa", "desktop");
    engine.attach(view);
    await settle();
    FakeWs.all[FakeWs.all.length - 1].says(hello, PROFILE, { t: "seed", offset: 100, len: 0 });
    await settle();
    engine.detach(view);
    engine.setParked(true);
    return engine;
  }

  it("shown without a press, it asks before the terminal is fitted", async () => {
    const sentAtRefit: string[][] = [];
    const view = viewIn({ refit: () => void sentAtRefit.push([...FakeWs.all[0].sent]) });
    const engine = await left(view, { ...HELLO, park: true });
    try {
      sentAtRefit.length = 0;
      engine.attach(view);
      expect(sentAtRefit).toEqual([[PARK, UNPARK]]);
      expect(FakeWs.all[0].sent).toEqual([PARK, UNPARK]);
    } finally {
      engine.dispose();
    }
  });

  it("a size changed meanwhile is told, and the list read again, once the panel is here, however late", async () => {
    for (const switched of [true, false]) {
      const refreshTerms = vi.fn();
      const view = viewIn({ refreshTerms });
      const engine = await left(view, { ...HELLO, park: true });
      try {
        engine.setComing(true);
        FakeWs.all[FakeWs.all.length - 1].says(
          { t: "resize", seq: 1, cols: 120, rows: 40, offset: 100 },
          { t: "sizechanged", seq: 2, cols: 120, rows: 40, by: "desk-1", offset: 100 },
        );
        await settle();
        if (!switched) engine.setComing(false);
        expect(engine.size).toEqual({ cols: 120, rows: 40 });
        expect(refreshTerms).not.toHaveBeenCalled();
        expect(engine.getState().transient).toBeNull();
        engine.attach(view);
        expect(refreshTerms).toHaveBeenCalledTimes(1);
        expect(engine.getState().transient).toBe("grid 120x40 by desk-1");
        // Once: the next return has nothing to say.
        engine.detach(view);
        engine.setParked(true);
        engine.attach(view);
        expect(refreshTerms).toHaveBeenCalledTimes(1);
        expect(engine.getState().transient).toBeNull();
      } finally {
        engine.dispose();
      }
    }
  });

  it("a program that took the mouse meanwhile still gets its hint; over an older tap nothing waits, as before", async () => {
    for (const park of [true, false]) {
      const view = viewIn({});
      const engine = await left(view, { ...HELLO, park });
      try {
        engine.setComing(true);
        const term = terms[terms.length - 1];
        term.buf.type = "alternate";
        term.sequence("h", [1049, 1000], "?");
        expect(engine.getState().transient).toBeNull();
        engine.attach(view);
        expect(engine.getState().transient).toBe(park ? "Shift-drag to select (Option-drag on Mac)" : null);
      } finally {
        engine.dispose();
      }
    }
  });
});

describe("a terminal opened with its newest lines only", () => {
  const seed = (more: Record<string, unknown> = {}): Record<string, unknown> => ({ t: "seed", offset: 900, len: 0, mseq: 6, ...more });
  const note = (): string | null | undefined => host.querySelector('[data-testid="kb-term-find-note"]')?.textContent;
  const search = (query: string): void => {
    const input = host.querySelector<HTMLInputElement>('[data-testid="kb-term-find-input"]')!;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  };
  async function openShort(id: string): Promise<{ term: FakeTerm; ws: FakeWs }> {
    await look(id);
    const ws = FakeWs.all[FakeWs.all.length - 1];
    ws.says(HELLO, PROFILE, seed({ partial: true }));
    await settle();
    return { term: terms[terms.length - 1], ws };
  }

  it.each([
    // Nothing found before: the search as it would have been made.
    ["old", "0+ matches in the last 2,000 lines, loading the rest", [0, 0, 3], "2 matches"],
    // It stood on a match: it still does, two rows further down.
    ["new", "2+ matches in the last 2,000 lines, loading the rest", [0, 2, 3], "3 matches"],
  ] as const)("Find fetches the rest, says so meanwhile, and searches again by itself (%s)", async (query, meanwhile, at, after) => {
    const { term, ws } = await openShort("aaaa");
    expect(ws.query.get("history")).toBe("2000");
    // Nobody reads the history yet.
    expect(FakeWs.all).toHaveLength(1);
    term.lines = ["new one", "new two"];
    act(() => host.querySelector<HTMLElement>('[data-testid="kb-term-find-toggle"]')!.click());
    await settle();
    expect(ws.closed).toEqual([1000]);
    const full = FakeWs.all[1];
    expect([full.query.get("from"), full.query.get("history")]).toEqual([null, null]);
    search(query);
    expect(note()).toBe(meanwhile);

    term.lines = ["old line, new then", "older", "new one", "new two"];
    full.says(HELLO, PROFILE, seed());
    await settle();
    expect(note()).toBe(after);
    expect(term.select).toHaveBeenLastCalledWith(...at);
    expect(FakeWs.all).toHaveLength(2);
    // The same terminal: the profile of a short join is that of a long one.
    expect(terms).toHaveLength(1);
  });

  it("Find that opens while the connection is away fetches the rest once it is back", async () => {
    const { ws } = await openShort("aaaa");
    ws.drops(1006);
    act(() => host.querySelector<HTMLElement>('[data-testid="kb-term-find-toggle"]')!.click());
    await pass(300);
    await settle();
    const back = FakeWs.all[1];
    expect([back.query.get("from"), back.query.get("history")]).toEqual(["900", "2000"]);
    back.says(HELLO);
    await settle();
    expect(back.closed).toEqual([1000]);
    expect([FakeWs.all[2].query.get("from"), FakeWs.all[2].query.get("history")]).toEqual([null, null]);
  });

  it("at the top nothing is fetched once the program has cleared its history; on the alternate screen it clears nothing", async () => {
    const { term, ws } = await openShort("aaaa");
    const toTop = async (): Promise<void> => {
      term.buf = { type: "normal", viewportY: 0, baseY: 40 };
      act(() => term.scrolled());
      await settle();
    };
    act(() => term.sequence("J", [2]));
    term.buf = { type: "alternate", viewportY: 0, baseY: 0 };
    act(() => term.sequence("J", [3]));
    await toTop();
    expect(ws.closed).toEqual([1000]);
    // The rest is there; then a long absence, and only the newest lines again.
    FakeWs.all[1].says(HELLO, PROFILE, seed(), seed({ partial: true }));
    await settle();
    term.buf = { type: "normal", viewportY: 0, baseY: 0 };
    act(() => term.sequence("J", [3]));
    await toTop();
    expect(FakeWs.all).toHaveLength(2);
    expect(FakeWs.all[1].closed).toEqual([]);
  });
});

describe("while nobody looks", () => {
  it("a parked terminal takes output and grid changes and does nothing to the page", async () => {
    const a = await openNew("aaaa");
    a.term.typed("ls");
    expect(a.ws.sent).toHaveLength(1);
    await openNew("bbbb");
    // The focus went before input was refused.
    expect(a.term.blur).toHaveBeenCalledTimes(1);
    const refetch = vi.spyOn(client, "invalidateQueries");
    a.ws.says(
      { t: "resize", seq: 1, offset: 100, cols: 80, rows: 24 },
      { t: "sizechanged", seq: 2, offset: 100, cols: 80, rows: 24, by: "local:1" },
      { t: "clipboard", offset: 100, data_b64: btoa("stolen") },
    );
    await settle();
    expect(a.term.resize).toHaveBeenLastCalledWith(80, 24);
    a.term.typed("x");
    act(() => void window.dispatchEvent(new Event("resize")));
    await pass(1_000);
    expect(a.ws.sent).toHaveLength(1);
    expect(writeText).not.toHaveBeenCalled();
    expect(refetch).not.toHaveBeenCalled();
    expect(rig.urls().filter((u) => u.includes("/aaaa/"))).toEqual([]);

    // The new grid is there when it comes back.
    await look("aaaa");
    expect(host.querySelector('[data-testid="kb-term-grid"]')?.textContent).toBe("80x24");
  });

  it("a full join on another grid rebuilds the terminal out of sight, and the next look shows it", async () => {
    const a = await openNew("aaaa");
    await openNew("bbbb");
    // The tap could not resume: a new epoch, a smaller grid.
    a.ws.says({ ...HELLO, epoch: "E2" }, { ...PROFILE, cols: 80, rows: 24 });
    await settle();
    expect(a.term.dispose).toHaveBeenCalledTimes(1);
    const rebuilt = terms[2];
    expect(rebuilt.element.closest("[data-kb-term-parking]")).not.toBeNull();
    FakeWs.all[2].says({ ...HELLO, epoch: "E2" }, { ...PROFILE, cols: 80, rows: 24 }, { t: "seed", offset: 40, len: 0 });
    await look("aaaa");
    expect(box().contains(rebuilt.element)).toBe(true);
    expect(terms).toHaveLength(3);
    expect(overlay()).toBeNull();
  });
});

describe("keys typed behind a request", () => {
  it("wait for its answer, also when the reader looks at another terminal meanwhile, whose keys do not wait", async () => {
    const a = await openNew("aaaa");
    let answered: () => void = () => {};
    const paste = inLine<void>("aaaa", {
      send: () =>
        new Promise<void>((resolve) => {
          answered = resolve;
        }),
    });
    act(() => a.term.typed("x"));
    act(() => a.term.typed("\r"));
    expect(a.ws.sent).toEqual([]);

    const b = await openNew("bbbb");
    act(() => b.term.typed("y"));
    expect(b.ws.sent).toEqual(['{"t":"input","data":"y"}']);
    expect(a.ws.sent).toEqual([]);

    answered();
    await paste;
    await settle();
    expect(a.ws.sent).toEqual(['{"t":"input","data":"x"}', '{"t":"input","data":"\\r"}']);
  });

  it("are not sent when the request fails", async () => {
    const a = await openNew("aaaa");
    let fail: (e: Error) => void = () => {};
    const paste = inLine<void>("aaaa", {
      send: () =>
        new Promise<void>((_resolve, reject) => {
          fail = reject;
        }),
    }).catch(() => {});
    vi.mocked(toast.err).mockClear();
    act(() => a.term.typed("x"));
    act(() => a.term.typed("\r"));
    fail(new Error("offline"));
    await paste;
    await settle();
    expect(a.ws.sent).toEqual([]);
    expect(toast.err).toHaveBeenCalledTimes(1);
    act(() => a.term.typed("z"));
    expect(a.ws.sent).toEqual(['{"t":"input","data":"z"}']);
  });
});

describe("who holds the terminal", () => {
  it("React's double effect run opens one connection, for a new terminal and for a kept one", async () => {
    act(() => root.render(<StrictMode>{panel("aaaa")}</StrictMode>));
    await settle();
    expect(tickets.minted).toEqual(["aaaa"]);
    expect(FakeWs.all).toHaveLength(1);
    FakeWs.all[0].says(...JOIN);
    await settle();
    act(() => root.render(<StrictMode>{panel("bbbb")}</StrictMode>));
    await settle();
    act(() => root.render(<StrictMode>{panel("aaaa")}</StrictMode>));
    await settle();
    expect(FakeWs.all.filter((w) => w.url.includes("/aaaa/"))).toHaveLength(1);
    expect(box().contains(terms[0].element)).toBe(true);
    expect(openTerminals().find((t) => t.shown)?.id).toBe("aaaa");
  });

  it("Close disconnects; any other way out keeps the terminal open", async () => {
    const a = await openNew("aaaa");
    act(() => root.render(<div />));
    expect(a.ws.closed).toEqual([]);
    expect(openTerminals()).toEqual([{ id: "aaaa", shown: false, asleep: false }]);

    const gone = vi.fn((_byFinger?: boolean, _back?: boolean) => root.render(<div />));
    await look("aaaa", gone);
    await act(async () => host.querySelector<HTMLElement>('[data-testid="kb-term-close"]')!.click());
    expect(gone.mock.calls).toEqual([[false, false]]);
    expect(a.ws.closed).toEqual([1000]);
    expect(a.term.dispose).toHaveBeenCalledTimes(1);
    expect(openTerminals()).toEqual([]);
  });

  it("a late cleanup does not take the terminal away from the panel that shows it now", async () => {
    const view = (el: HTMLElement): EngineView => ({
      host: () => el,
      refit: () => {},
      refitPending: () => {},
      offset: () => {},
      refreshTerms: () => {},
      openPicture: () => {},
      bell: () => {},
      idLinks: () => ({ dispatchEnabled: false, boundSid: undefined }),
      agentKeys: () => ({}),
      covered: () => false,
      coveredTo: () => null,
      moveReader: () => {},
      pickedInReader: () => false,
    });
    const [one, two] = [document.createElement("div"), document.createElement("div")];
    const [old, now] = [view(one), view(two)];
    const engine = new TermEngine("aaaa", "desktop");
    try {
      engine.attach(old);
      await settle();
      FakeWs.all[0].says(...JOIN);
      engine.attach(now);
      engine.detach(old);
      expect(terms[0].element.parentElement).toBe(two);
      expect(engine.sendInput("x")).toBe(true);
    } finally {
      engine.dispose();
    }
  });

  it.each([
    ["phone", "phone"],
    ["desktop", null],
  ] as const)("a %s engine names the profile %s on its first connect and on a resume", async (kind, profile) => {
    const engine = new TermEngine("aaaa", kind);
    try {
      await settle();
      FakeWs.all[0].says(...JOIN);
      engine.sleep();
      engine.wake();
      await settle();
      expect(FakeWs.all.map((w) => [w.query.get("from"), w.query.get("profile")])).toEqual([
        [null, profile],
        ["100", profile],
      ]);
    } finally {
      engine.dispose();
    }
  });

  it("a phone that joined with the long history keeps its terminal when a newer tap names the short one", async () => {
    const engine = new TermEngine("aaaa", "phone");
    try {
      await settle();
      FakeWs.all[0].says(...JOIN);
      engine.sleep();
      engine.wake();
      await settle();
      FakeWs.all[1].says(HELLO, { ...PROFILE, scrollback: 20_000 });
      expect(terms).toHaveLength(1);
      expect(terms[0].options.scrollback).toBe(20_000);
      expect(terms[0].dispose).not.toHaveBeenCalled();
      // Not rebuilt, so not joined from the start either.
      expect(FakeWs.all).toHaveLength(2);
    } finally {
      engine.dispose();
    }
  });
});

it("Close says whether a finger pressed it: the terminal that stays gets no keyboard then", async () => {
  const gone = vi.fn();
  await openNew("aaaa");
  await look("aaaa", gone);
  act(() => tap(host.querySelector('[data-testid="kb-term-close"]')!));
  expect(gone.mock.calls).toEqual([[true, false]]);
});

describe("the keyboard after the operator opened a terminal (focusIntent.ts)", () => {
  const typing = (): boolean => document.activeElement?.closest(".xterm") != null;

  it("goes in when the stream is live, not before, and does exactly what a click into the terminal does", async () => {
    const reports = '{"t":"input","data":"\\u001b[I"}';
    /** Everything the page and the server hear from here on. */
    const effects = async (ws: FakeWs, act_: () => void | Promise<void>): Promise<unknown> => {
      const from = { sent: ws.sent.length, calls: rig.calls.length };
      const scrolled = vi.fn();
      const refetch = vi.spyOn(client, "invalidateQueries");
      vi.stubGlobal("scrollTo", scrolled);
      Element.prototype.scrollIntoView = scrolled;
      await act_();
      await pass(1_000);
      Reflect.deleteProperty(Element.prototype, "scrollIntoView");
      return {
        typing: typing(),
        sent: ws.sent.slice(from.sent),
        requests: rig.calls.slice(from.calls).map((c) => c.url),
        scrolled: scrolled.mock.calls.length,
        refetched: refetch.mock.calls.length,
      };
    };
    const a = await openNew("aaaa");
    a.term.reports = true;
    await pass(1_000);
    const clicked = await effects(a.ws, () => act(() => box().click()));

    act(() => askFocus("bbbb"));
    await look("bbbb");
    expect(typing()).toBe(false);
    const ws = FakeWs.all[1];
    ws.says(...JOIN);
    await settle();
    const b = terms[1];
    b.reports = true;
    expect(b.focus).toHaveBeenCalledTimes(1);
    expect(typing()).toBe(true);
    expect(host.querySelector(".kb-term--typing")).not.toBeNull();
    await pass(1_000);

    // The same terminal and the same page again, asked for this time.
    act(() => (document.activeElement as HTMLElement).blur());
    const asked = await effects(ws, () => act(() => askFocus("bbbb")));
    expect(asked).toEqual(clicked);
    expect(asked).toEqual({ typing: true, sent: [reports], requests: [], scrolled: 0, refetched: 0 });
  });

  it("a kept terminal has it as soon as its panel is there, and a program that asked for nothing hears nothing", async () => {
    const a = await openNew("aaaa");
    await openNew("bbbb");
    act(() => askFocus("aaaa"));
    await look("aaaa");
    expect(a.term.focus).toHaveBeenCalledTimes(1);
    expect(a.term.element.contains(document.activeElement)).toBe(true);
    // The panel says so: the frame around the pane, and the words in More.
    expect(host.querySelector(".kb-term--typing")).not.toBeNull();
    expect(a.ws.sent).toEqual([]);
  });

  it("is not taken by a page nobody opened, nor again by a reconnect", async () => {
    const a = await openNew("aaaa");
    expect(a.term.focus).not.toHaveBeenCalled();
    act(() => askFocus("aaaa"));
    expect(a.term.focus).toHaveBeenCalledTimes(1);
    act(() => (document.activeElement as HTMLElement).blur());
    a.ws.drops(1012);
    await pass(2_000);
    FakeWs.all[1].says(HELLO);
    await settle();
    expect(box().dataset.kbTermPhase).toBe("live");
    expect(a.term.focus).toHaveBeenCalledTimes(1);
  });

  it("never goes into a terminal that ended", async () => {
    const a = await openNew("aaaa");
    a.ws.says({ t: "exit", code: 0, offset: 100 });
    act(() => askFocus("aaaa"));
    expect(a.term.focus).not.toHaveBeenCalled();
    // Its row says so while its last screen still streams in.
    list.terms = [{ id: "bbbb", harness: "omp", cwd: "/w", pane_dead: true }];
    act(() => askFocus("bbbb"));
    const b = await openNew("bbbb");
    expect(box().dataset.kbTermPhase).toBe("live");
    expect(b.term.focus).not.toHaveBeenCalled();
  });

  it("never on the phone layout", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.startsWith("(max-width"),
      media: q,
      addEventListener() {},
      removeEventListener() {},
    }));
    act(() => askFocus("aaaa"));
    const a = await openNew("aaaa");
    expect(a.term.focus).not.toHaveBeenCalled();
  });
});
