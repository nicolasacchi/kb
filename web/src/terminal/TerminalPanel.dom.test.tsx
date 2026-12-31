// @vitest-environment jsdom
// FUTERMFIT — the desktop panel's fit, chip, status line and theme wiring, with
// the xterm engine, the session machine and the picture layer faked (the real
// engine is covered by the e2e specs). Only the DOM seams the panel owns are
// real here: the host, its box, the toggle/resize observers and the controls.

import { act } from "react";
import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRow } from "../api/terms";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// ------------------------------------------------------------------ fakes

interface FakeTermInst {
  cols: number;
  rows: number;
  options: {
    fontSize: number;
    fontFamily: string;
    theme?: { background?: string };
    minimumContrastRatio?: number;
    drawBoldTextInBrightColors?: boolean;
    customGlyphs?: boolean;
    screenReaderMode?: boolean;
  };
  element?: HTMLElement;
  clearTextureAtlas: ReturnType<typeof vi.fn>;
  keyHandler?: (ev: Record<string, unknown>) => boolean;
  onDataCb?: (d: string) => void;
  linkProvider?: { provideLinks(y: number, cb: (l?: Array<Record<string, unknown>>) => void): void };
  scrollCbs: Array<() => void>;
  bellCbs: Array<() => void>;
  titleCbs: Array<(t: string) => void>;
  selection: string;
  buf: { viewportY: number; baseY: number; length: number; lines: Array<{ text: string; wrapped: boolean }> };
  scrollToBottom: ReturnType<typeof vi.fn>;
  focus: ReturnType<typeof vi.fn>;
  select: ReturnType<typeof vi.fn>;
  paste: ReturnType<typeof vi.fn>;
  resize: ReturnType<typeof vi.fn>;
}
const terms: FakeTermInst[] = [];

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols: number;
    rows: number;
    options: FakeTermInst["options"];
    element: HTMLElement | undefined;
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    clearTextureAtlas = vi.fn();
    keyHandler: ((ev: Record<string, unknown>) => boolean) | undefined;
    onDataCb: ((d: string) => void) | undefined;
    linkProvider: FakeTermInst["linkProvider"];
    scrollCbs: Array<() => void> = [];
    bellCbs: Array<() => void> = [];
    titleCbs: Array<(t: string) => void> = [];
    selection = "";
    buf = { viewportY: 0, baseY: 0, length: 1, lines: [] as Array<{ text: string; wrapped: boolean }> };
    scrollToBottom = vi.fn();
    focus = vi.fn();
    select = vi.fn();
    paste = vi.fn();
    get buffer() {
      const b = this.buf;
      return {
        active: {
          viewportY: b.viewportY,
          baseY: b.baseY,
          length: b.lines.length || b.length,
          getLine: (i: number) => {
            const l = b.lines[i];
            return l ? { translateToString: () => l.text, isWrapped: l.wrapped } : undefined;
          },
        },
        normal: { length: b.lines.length || b.length },
      };
    }
    hasSelection(): boolean {
      return this.selection !== "";
    }
    clearSelection(): void {
      this.selection = "";
    }
    getSelection(): string {
      return this.selection;
    }
    registerLinkProvider(p: FakeTermInst["linkProvider"]): void {
      this.linkProvider = p;
    }
    onScroll(cb: () => void): void {
      this.scrollCbs.push(cb);
    }
    onWriteParsed(cb: () => void): void {
      this.scrollCbs.push(cb);
    }
    onBell(cb: () => void): void {
      this.bellCbs.push(cb);
    }
    onTitleChange(cb: (t: string) => void): void {
      this.titleCbs.push(cb);
    }
    blur(): void {}
    scrollLines(): void {}
    constructor(o: {
      cols: number;
      rows: number;
      fontSize: number;
      fontFamily: string;
      theme?: { background?: string };
      minimumContrastRatio?: number;
      drawBoldTextInBrightColors?: boolean;
      customGlyphs?: boolean;
      screenReaderMode?: boolean;
    }) {
      this.cols = o.cols;
      this.rows = o.rows;
      this.options = {
        fontSize: o.fontSize,
        fontFamily: o.fontFamily,
        theme: o.theme,
        minimumContrastRatio: o.minimumContrastRatio,
        drawBoldTextInBrightColors: o.drawBoldTextInBrightColors,
        customGlyphs: o.customGlyphs,
        screenReaderMode: o.screenReaderMode,
      };
      terms.push(this as unknown as FakeTermInst);
    }
    open(host: HTMLElement): void {
      const el = document.createElement("div");
      el.className = "xterm";
      const screen = document.createElement("div");
      screen.className = "xterm-screen";
      // The rendered screen is cols x cellW by rows x cellH per px of font size (the probe's cell).
      Object.defineProperty(screen, "offsetWidth", { get: () => this.cols * probe.cellW * this.options.fontSize });
      Object.defineProperty(screen, "offsetHeight", { get: () => this.rows * probe.cellH * this.options.fontSize });
      el.appendChild(screen);
      if (helperInput.on) {
        // xterm's own input, where the keyboard is while the reader types into the terminal.
        const input = document.createElement("textarea");
        input.className = "xterm-helper-textarea";
        el.appendChild(input);
      }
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
    resize = vi.fn((cols: number, rows: number): void => {
      this.cols = cols;
      this.rows = rows;
    });
    reset(): void {}
    write(_d: unknown, done?: () => void): void {
      done?.();
    }
    dispose(): void {}
  },
}));
const mouseMode = vi.hoisted(() => ({ v: "none" as string }));
// Whether the fake terminal mounts xterm's input element (the tests of keyboard focus turn it on).
const helperInput = vi.hoisted(() => ({ on: false }));
vi.mock("./altState", async (orig) => {
  const real = await orig<typeof import("./altState")>();
  return {
    ...real,
    altStateOf: (t: object | null | undefined) => {
      const s = real.altStateOf(t);
      return mouseMode.v === "none" ? s : { ...s, mouse: mouseMode.v };
    },
  };
});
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
// TERMPERF: the real header, with its renders counted.
const headerRenders = vi.hoisted(() => ({ n: 0 }));
vi.mock("./TermHeader", async (orig) => {
  const real = await orig<typeof import("./TermHeader")>();
  return {
    ...real,
    TermHeader: (p: Parameters<typeof real.TermHeader>[0]) => {
      headerRenders.n += 1;
      return <real.TermHeader {...p} />;
    },
  };
});

const setGfxTheme = vi.fn();
const gfxMetrics = vi.fn();
vi.mock("./gfx", () => ({
  attachGfx: () => ({
    dispose() {},
    notifyMetricsChanged: () => gfxMetrics(),
    markLive() {},
    onImageDef() {},
    onGfxReset() {},
    onFullJoin() {},
    onReset() {},
    setTheme: (bg: string) => setGfxTheme(bg),
    media: {},
  }),
}));

interface SessionOpts {
  callbacks: { onProfile(p: unknown): void; onViewer(v: string): void; onState(s: unknown): void };
  sink: { resize(cols: number, rows: number): void };
  effects: {
    openSocket(
      url: string,
      handlers: { onMessageBinary(b: Uint8Array): void; onMessageText(t: string): void; onClose(code: number, reason: string): void },
    ): unknown;
    mintTicket(termId: string, signal?: AbortSignal): Promise<{ ticket: string }>;
  };
}
let lastSession: SessionOpts | null = null;
const sessionStart = vi.fn();
const kickMock = vi.fn();
const sendInputMock = vi.fn();
const setHiddenMock = vi.fn();
vi.mock("./session", async () => {
  const { FakeTermSession } = await import("./session.testkit");
  return {
    TermSession: class extends FakeTermSession {
      constructor(o: SessionOpts) {
        super();
        lastSession = o;
      }
      start(): void {
        sessionStart();
      }
      kick(): void {
        kickMock();
      }
      sendInput(d: string): boolean {
        sendInputMock(d);
        return true;
      }
      setHidden(h: boolean): void {
        setHiddenMock(h);
      }
    },
  };
});

let liveRows: Array<Record<string, unknown>> = [];
vi.mock("../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: liveRows, loading: false }),
}));

const dispatchFlag = vi.hoisted(() => ({ v: false }));
vi.mock("./useIdLinkGate", () => ({ useIdLinkDispatch: () => dispatchFlag.v }));

let rows: Partial<TermRow>[] = [];
// The list is a query here too, as in the product: a read of `["terms"]` re-renders the panel with
// `rows` as they are then, and the panel can ask what was read and when. By default it was read
// "after" anything a test does (`listIsOld` says otherwise).
let listReads = 0;
let onListRead: (() => void) | null = null;
let listReadAt = (): number => Date.now() + 3_600_000;
const listIsOld = (): void => {
  listReadAt = () => 1;
};
vi.mock("./useTerms", () => ({
  useTerms: () => {
    useQuery({
      queryKey: ["terms"],
      queryFn: async () => {
        listReads += 1;
        onListRead?.();
        return rows;
      },
      initialData: () => rows,
      initialDataUpdatedAt: () => listReadAt(),
      staleTime: Infinity,
      retry: false,
    });
    return { terms: rows, isLoading: false };
  },
  isHeldTerm: () => false,
}));

const probe = { cellW: 0.6, cellH: 1.32 };
vi.mock("./cellProbe", () => ({ measureCellRatio: () => ({ ...probe }) }));

let gate: { ready: Promise<boolean>; done: Promise<void> } = { ready: Promise.resolve(true), done: Promise.resolve() };
vi.mock("./fonts", async (orig) => ({ ...(await orig<typeof import("./fonts")>()), fontGate: () => gate }));

// The real stash. A new engine asks for its ticket at once: one more request, which only the tests about it
// (`ahead.on`) want among the ones they count and answer.
const ahead = vi.hoisted(() => ({ on: false }));
vi.mock("./ticketStash", async (orig) => {
  const real = await orig<typeof import("./ticketStash")>();
  return {
    ...real,
    mintAhead: (id: string) => (ahead.on ? real.mintAhead(id) : (signal?: AbortSignal) => real.mintOrTake(id, signal)),
  };
});

const readThemeMock = vi.fn();
vi.mock("./theme", () => ({ readTheme: (...a: unknown[]) => readThemeMock(...a) }));

const confirmMock = vi.fn(async () => true);
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock, useConfirmOptional: () => confirmMock }));
vi.mock("../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));

import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { TERMINAL_TOKENS } from "@kb/ui/themes/terminal.gen";
import { TerminalPanel } from "./TerminalPanel";
import { clearPool } from "./enginePool";
import { FramedContext, __resetPageFullscreen, pageFullscreen } from "./pageFullscreen";
import { resetHideBarForTest } from "./barHide";
import { TERM_FONT_KEY, __resetTermFont } from "./termFont";
import { LEAVE_HINT } from "./barFocus";
import { CONV_HINT_TEXT } from "./convview/useConvViewPanel";
import { GRID_FOLLOW_MS } from "./fitMismatch";
import { offerFind, takeFind } from "./findOffer";
import { LIVE_SESSIONS_KEY } from "../hooks/useLiveSessions";
import { resetInitialInput } from "./initialInput";
import { LINK_DEFER_MS } from "./linkClick";
import { DISPATCH_HINT } from "./idLinks";
import { __resetTicketStash, premintTicket } from "./ticketStash";
import { rigFetch, settle, type FetchRig } from "./phone/driveTestkit";

// ---------------------------------------------------------------- harness

let host: HTMLElement | null = null;
let root: Root | null = null;
let rig: FetchRig;
let box = { w: 1400, h: 800 };
let roCallbacks: Array<() => void> = [];

const PROFILE = {
  t: "profile", xterm: "", serialize: "", width: "", image: "", cols: 201, rows: 48, scrollback: 50_000,
  scroll_on_erase_in_display: true, cell_px_w: 8, cell_px_h: 17, theme: null,
};

beforeEach(() => {
  // A test that failed while it unmounted never reached its own clear; its terminal is not this test's.
  clearPool();
  window.localStorage.clear();
  resetHideBarForTest();
  terms.length = 0;
  lastSession = null;
  sessionStart.mockReset();
  kickMock.mockReset();
  sendInputMock.mockReset();
  setGfxTheme.mockReset();
  gfxMetrics.mockReset();
  setHiddenMock.mockReset();
  confirmMock.mockClear();
  gate = { ready: Promise.resolve(true), done: Promise.resolve() };
  box = { w: 1400, h: 800 };
  probe.cellW = 0.6;
  probe.cellH = 1.32;
  rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
  listReads = 0;
  onListRead = null;
  listReadAt = () => Date.now() + 3_600_000;
  liveRows = [];
  resetInitialInput();
  readThemeMock.mockReset();
  readThemeMock.mockReturnValue({ background: "#111111" });
  roCallbacks = [];
  rig = rigFetch();
  __resetTicketStash();
  ahead.on = false;
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => box.w });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => box.h });
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    constructor(cb: () => void) {
      roCallbacks.push(cb);
    }
    observe(): void {}
    disconnect(): void {}
  };
});

afterEach(() => {
  act(() => root?.unmount());
  clearPool();
  host?.remove();
  host = root = null;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientHeight;
  vi.unstubAllGlobals();
});

async function mountPanel(): Promise<void> {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const qc = new QueryClient();
  act(() =>
    root!.render(
      <QueryClientProvider client={qc}>
        <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
      </QueryClientProvider>,
    ),
  );
  await settle(4);
}

async function profile(): Promise<FakeTermInst> {
  act(() => lastSession!.callbacks.onProfile(PROFILE));
  await settle(2);
  return terms[0];
}

const q = (id: string): HTMLElement | null => host!.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const text = (id: string): string => q(id)?.textContent ?? "";
/** DK-TERM-A: the More menu is a popover: open it, then press a row (a press closes it again). */
const openMore = (): void => {
  if (q("kb-term-more")!.getAttribute("aria-expanded") === "true") return;
  act(() => void q("kb-term-more")!.click());
};
const pressRow = (id: string): void => {
  openMore();
  act(() => void q(id)!.click());
};

// ------------------------------------------------------------------ tests

describe("fit", () => {
  it("fits the whole grid at the first Profile (font 11 for 201x48 in 1400x800) and the chip says so", async () => {
    await mountPanel();
    const term = await profile();
    expect(term.options.fontSize).toBe(11);
    expect(text("kb-term-grid")).toBe("201x48 · free");
    expect(text("kb-term-font")).toBe("font 11px");
    expect(q("kb-term-cropped")).toBeNull();
  });

  it("shows the Cropped hint when the font floor still cannot hold the grid", async () => {
    box = { w: 800, h: 800 };
    await mountPanel();
    const term = await profile();
    expect(term.options.fontSize).toBe(9);
    expect(text("kb-term-font")).toBe("font 9px");
    expect(q("kb-term-cropped")).not.toBeNull();
  });

  it("never fits at zero width, then fits when the host gets a box (the closed <details> case)", async () => {
    box = { w: 0, h: 0 };
    await mountPanel();
    const term = await profile();
    const initial = term.options.fontSize;
    expect(q("kb-term-font")).toBeNull();
    box = { w: 1400, h: 800 };
    act(() => roCallbacks.forEach((cb) => cb()));
    await new Promise((r) => setTimeout(r, 150));
    await settle(2);
    expect(initial).not.toBe(11);
    expect(term.options.fontSize).toBe(11);
  });

  it("the stream opens only after the font gate; a face that loads LATE re-assigns the family, clears the atlas and refits", async () => {
    let finish: () => void = () => {};
    gate = {
      ready: Promise.resolve(false),
      done: new Promise<void>((r) => {
        finish = r;
      }),
    };
    await mountPanel();
    expect(sessionStart).toHaveBeenCalledTimes(1);
    const term = await profile();
    const family = term.options.fontFamily;
    expect(term.options.fontSize).toBe(11);
    // The real face is narrower and shorter: a re-measure gives a bigger font.
    probe.cellW = 0.5;
    probe.cellH = 1.2;
    finish();
    await settle(4);
    expect(term.options.fontFamily).not.toBe(family);
    expect(term.options.fontFamily.startsWith(family)).toBe(true);
    expect(term.clearTextureAtlas).toHaveBeenCalled();
    expect(term.options.fontSize).toBe(13);
    expect(text("kb-term-font")).toBe("font 13px");
  });

  it("does not open the stream before the gate resolves", async () => {
    let open: (v: boolean) => void = () => {};
    gate = { ready: new Promise<boolean>((r) => (open = r)), done: Promise.resolve() };
    await mountPanel();
    expect(sessionStart).not.toHaveBeenCalled();
    open(true);
    await settle(4);
    expect(sessionStart).toHaveBeenCalledTimes(1);
  });

  it("a window resize refits the font; while the stream is not live it sends no take-size or resize", async () => {
    await mountPanel();
    const term = await profile();
    expect(term.options.fontSize).toBe(11);
    box = { w: 1900, h: 1000 };
    act(() => {
      window.dispatchEvent(new Event("resize"));
      roCallbacks.forEach((cb) => cb());
    });
    await new Promise((r) => setTimeout(r, 400));
    await settle(2);
    expect(term.options.fontSize).toBe(15);
    expect(rig.calls).toHaveLength(0);
  });

  it("on a live stream the grid follows a window resize: one take for the new box, once it has held still", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "kb-term" }];
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    const takes = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json);
    const before = takes().length;
    box = { w: 1900, h: 1000 };
    act(() => {
      window.dispatchEvent(new Event("resize"));
      roCallbacks.forEach((cb) => cb());
    });
    await new Promise((r) => setTimeout(r, 100));
    expect(takes()).toHaveLength(before);
    for (let i = 0; i < 100 && takes().length === before; i += 1) {
      await new Promise((r) => setTimeout(r, 25));
      await settle(1);
    }
    await settle(4);
    // 1900 / (0.6 * 14) and 1000 / (1.32 * 14)
    expect(takes().slice(before)).toEqual([{ cols: 226, rows: 54, viewer: "ws-viewer00001" }]);
    expect(text("kb-term-status")).toBe("");
    expect(rig.urls().every((u) => u.endsWith("/take-size"))).toBe(true);
  });
});

describe("the fit seam (data-kb-term-fit)", () => {
  const fitAttr = (): string | null => host!.querySelector("[data-kb-term]")!.getAttribute("data-kb-term-fit");
  const until = async (want: string): Promise<void> => {
    for (let i = 0; i < 40 && fitAttr() !== want; i += 1) {
      await new Promise((r) => setTimeout(r, 25));
      await settle(1);
    }
  };

  it("is pending the moment a resize is observed and settled only after the last verification pass", async () => {
    await mountPanel();
    await profile();
    await until("settled");
    expect(fitAttr()).toBe("settled");
    box = { w: 1900, h: 1000 };
    act(() => roCallbacks.forEach((cb) => cb()));
    // Armed but not yet run (the 100 ms debounce): the box may still move.
    expect(fitAttr()).toBe("pending");
    await new Promise((r) => setTimeout(r, 110));
    await settle(1);
    expect(fitAttr()).toBe("pending");
    await until("settled");
    expect(fitAttr()).toBe("settled");
  });

  it("stays pending from a late font face until the refit that face causes has verified", async () => {
    let finish: () => void = () => {};
    gate = {
      ready: Promise.resolve(false),
      done: new Promise<void>((r) => {
        finish = r;
      }),
    };
    await mountPanel();
    await profile();
    await until("settled");
    expect(fitAttr()).toBe("settled");
    finish();
    await settle(2);
    expect(fitAttr()).toBe("pending");
    await until("settled");
    expect(fitAttr()).toBe("settled");
  });

  it("TERMPERF: a refit of an unchanged box settles without writing the font again; a box that moved is fitted", async () => {
    await mountPanel();
    const term = await profile();
    await until("settled");
    let font = term.options.fontSize;
    let writes = 0;
    Object.defineProperty(term.options, "fontSize", {
      configurable: true,
      get: () => font,
      set: (v: number) => {
        writes += 1;
        font = v;
      },
    });
    const resized = async (): Promise<void> => {
      act(() => roCallbacks.forEach((cb) => cb()));
      expect(fitAttr()).toBe("pending");
      await new Promise((r) => setTimeout(r, 110));
      await settle(1);
      await until("settled");
      expect(fitAttr()).toBe("settled");
    };
    await resized();
    expect(writes).toBe(0);
    expect(font).toBe(11);
    box = { w: 1900, h: 1000 };
    await resized();
    expect(writes).toBeGreaterThan(0);
    expect(font).toBeGreaterThan(11);
  });
});

describe("chip and controls", () => {
  it("names the owner in the chip: web, local attach, another owner", async () => {
    await mountPanel();
    await profile();
    for (const [owner, label] of [
      ["kb-term", "201x48 · web"],
      ["local:9", "201x48 · local attach"],
      ["desk-1", "201x48 · desk-1"],
      [null, "201x48 · free"],
    ] as const) {
      rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: owner }];
      act(() => root!.render(<QueryClientProvider client={new QueryClient()}><TerminalPanel termId="abcd1234" sid="s1" harness="omp" /></QueryClientProvider>));
      expect(text("kb-term-grid")).toBe(label);
    }
  });

  it("claims no owner while the list has no row for the term (unknown is not free)", async () => {
    rows = [];
    await mountPanel();
    await profile();
    expect(text("kb-term-grid")).not.toContain("free");
    expect(text("kb-term-grid")).not.toContain("·");
  });

  it("dims the panel while it is not live", async () => {
    await mountPanel();
    expect(q("kb-terminal")!.className).toContain("kb-term--idle");
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    expect(q("kb-terminal")!.className).not.toContain("kb-term--idle");
  });

  it("Fit to window posts the measured dims with the hello's viewer and reports in the aria-live status line inside the panel", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "local:9" }];
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    // 1400 / (0.6 * 14) and 800 / (1.32 * 14)
    expect(rig.calls[0].json).toEqual({ cols: 166, rows: 43, viewer: "ws-viewer00001" });
    expect(confirmMock).not.toHaveBeenCalled();
    const status = q("kb-term-status")!;
    expect(status.getAttribute("aria-live")).toBe("polite");
    expect(status.closest(".kb-term")).not.toBeNull();
    expect(status.textContent).toBe("Took the grid from the local attach; it now watches (166x43).");
  });

  it("Release grid shows only for owner kb-term and posts release-size", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "kb-term" }];
    await mountPanel();
    await profile();
    expect(q("kb-term-release")).not.toBeNull();
    act(() => q("kb-term-release")!.click());
    await settle(10);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/release-size"]);
    expect(text("kb-term-status")).toBe("Released the grid.");
  });

  it("the status sentence clears itself 8 s after the LAST one: a newer sentence is not cleared by the older one's timer", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "kb-term" }];
    await mountPanel();
    await profile();
    const timers = vi.spyOn(window, "setTimeout");
    const clears = (): Array<() => void> => timers.mock.calls.filter((c) => c[1] === 8000).map((c) => c[0] as () => void);
    try {
      rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
      act(() => q("kb-term-fit")!.click());
      await settle(10);
      expect(text("kb-term-status")).toBe("Grid set to 166x43.");
      act(() => q("kb-term-release")!.click());
      await settle(10);
      expect(text("kb-term-status")).toBe("Released the grid.");
      expect(clears()).toHaveLength(2);
      // The first sentence's timer (had it still fired) leaves the newer sentence alone.
      act(() => clears()[0]());
      expect(text("kb-term-status")).toBe("Released the grid.");
      act(() => clears()[1]());
      expect(text("kb-term-status")).toBe("");
      // Still the live region it was.
      expect(q("kb-term-status")!.getAttribute("role")).toBe("status");
    } finally {
      timers.mockRestore();
    }
  });

  it("when the list cannot say who owns the grid, the runner's answer to our own take names the web, and Release frees it", async () => {
    rows = [];
    await mountPanel();
    await profile();
    expect(text("kb-term-grid")).toBe("201x48");
    expect(q("kb-term-release")).toBeNull();
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(text("kb-term-grid")).toBe("201x48 · web");
    expect(q("kb-term-release")).not.toBeNull();
    act(() => q("kb-term-release")!.click());
    await settle(10);
    expect(text("kb-term-grid")).toBe("201x48 · free");
    expect(q("kb-term-release")).toBeNull();
  });

  it("a change of the list row's owner retires the hint (a local attach that took the grid after us shows)", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    await mountPanel();
    await profile();
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(text("kb-term-grid")).toBe("201x48 · web");
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "local:9" }];
    act(() => root!.render(<QueryClientProvider client={new QueryClient()}><TerminalPanel termId="abcd1234" sid="s1" harness="omp" /></QueryClientProvider>));
    await settle(2);
    expect(text("kb-term-grid")).toBe("201x48 · local attach");
  });

  it("has exactly one Close (the panel's own)", async () => {
    await mountPanel();
    expect(host!.querySelectorAll('[data-testid="kb-term-close"]')).toHaveLength(1);
  });
});

describe("theme", () => {
  it("constructs the terminal with a minimum contrast ratio, explicit bright colours and custom glyphs", async () => {
    await mountPanel();
    const term = await profile();
    expect(term.options.minimumContrastRatio).toBe(4.5);
    expect(term.options.drawBoldTextInBrightColors).toBe(false);
    expect(term.options.customGlyphs).toBe(true);
  });

  it("re-reads the theme when the SPA theme changes, repainting the host and the picture layer", async () => {
    await mountPanel();
    const term = await profile();
    expect(term.options.theme).toEqual({ background: "#111111" });
    readThemeMock.mockReturnValue({ background: "#fafafa" });
    act(() => {
      window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    });
    expect(term.options.theme).toEqual({ background: "#fafafa" });
    expect(readThemeMock).toHaveBeenCalledTimes(2);
    expect((host!.querySelector("[data-kb-term]") as HTMLElement).style.background).toBe("rgb(250, 250, 250)");
    expect(setGfxTheme).toHaveBeenCalledWith("#fafafa");
  });

  it("a change for another terminal is not set again here: the colours a program chose stay", async () => {
    await mountPanel();
    const term = await profile();
    const before = term.options.theme;
    readThemeMock.mockReturnValue({ background: "#111111" });
    setGfxTheme.mockClear();
    act(() => void window.dispatchEvent(new Event(THEME_APPLIED_EVENT)));
    expect(term.options.theme).toBe(before);
    expect(setGfxTheme).not.toHaveBeenCalled();
  });

  it("More's Colours row draws this terminal in the other kind on the same Terminal, and back", async () => {
    await mountPanel();
    const term = await profile();
    const pane = host!.querySelector<HTMLElement>(".kb-term__pane")!;
    expect(pane.getAttribute("data-kb-term-look")).toBe("dark");
    expect(pane.hasAttribute("data-kbc-theme")).toBe(false);
    openMore();
    expect(q("kb-term-colours")!.textContent).toContain("Colours: dark");
    pressRow("kb-term-colours");
    // The box wears the light half too, so the state card and the Conversation view do.
    expect(pane.getAttribute("data-kb-term-look")).toBe("light");
    expect(pane.classList.contains("kbc-scope")).toBe(true);
    expect(pane.getAttribute("data-kbc-theme")).toBe("kb-classic-light");
    const [, source] = readThemeMock.mock.calls[readThemeMock.mock.calls.length - 1] as [unknown, { getPropertyValue(n: string): string }];
    expect(source.getPropertyValue("--bg")).toBe(TERMINAL_TOKENS["kb-classic-light"]["--bg"]);
    expect(terms).toHaveLength(1);
    pressRow("kb-term-colours");
    expect(pane.getAttribute("data-kb-term-look")).toBe("dark");
    expect(pane.hasAttribute("data-kbc-theme")).toBe(false);
    expect(term.options.theme).toEqual({ background: "#111111" });
    expect(window.localStorage.getItem("kb.term.looks")).toBeNull();
  });

  it("the host starts with the terminal's own background", async () => {
    await mountPanel();
    await profile();
    expect((host!.querySelector("[data-kb-term]") as HTMLElement).style.background).toBe("rgb(17, 17, 17)");
  });
});

// ----------------------------------------------------------- FUTERMFULL

const keyEv = (o: Record<string, unknown>) => ({
  type: "keydown",
  key: "c",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  preventDefault: vi.fn(),
  ...o,
});

describe("input state", () => {
  it("starts as 'click to type' with no focus() on mount, says 'typing' on focus and back on blur", async () => {
    await mountPanel();
    const term = await profile();
    expect(term.focus).not.toHaveBeenCalled();
    expect(text("kb-term-input")).toBe("click to type");
    expect(q("kb-terminal")!.className).not.toContain("kb-term--typing");
    const view = host!.querySelector("[data-kb-term]")!;
    act(() => view.dispatchEvent(new FocusEvent("focusin", { bubbles: true })));
    expect(text("kb-term-input")).toBe("typing");
    expect(q("kb-terminal")!.className).toContain("kb-term--typing");
    act(() => view.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    expect(text("kb-term-input")).toBe("click to type");
  });
});

describe("copy, paste and links", () => {
  it("Ctrl+C with a selection copies it and sends nothing; without one the key is left to xterm (^C)", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await mountPanel();
    const term = await profile();
    term.selection = "picked text";
    const withSel = keyEv({ ctrlKey: true });
    expect(term.keyHandler!(withSel)).toBe(false);
    expect(withSel.preventDefault).toHaveBeenCalled();
    expect(writeText).toHaveBeenCalledWith("picked text");
    term.selection = "";
    const none = keyEv({ ctrlKey: true });
    expect(term.keyHandler!(none)).toBe(true);
    expect(none.preventDefault).not.toHaveBeenCalled();
    expect(writeText).toHaveBeenCalledTimes(1);
  });

  it("Ctrl+Shift+C copies and Ctrl+Shift+V is the browser's paste (swallowed by xterm, not prevented)", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await mountPanel();
    const term = await profile();
    term.selection = "abc";
    expect(term.keyHandler!(keyEv({ ctrlKey: true, shiftKey: true, key: "C" }))).toBe(false);
    expect(writeText).toHaveBeenCalledWith("abc");
    const paste = keyEv({ ctrlKey: true, shiftKey: true, key: "V" });
    expect(term.keyHandler!(paste)).toBe(false);
    expect(paste.preventDefault).not.toHaveBeenCalled();
  });

  it("the link provider returns a wrapped URL on both rows and Ctrl-click opens it with noopener,noreferrer", async () => {
    const open = vi.spyOn(window, "open").mockImplementation(() => null);
    await mountPanel();
    const term = await profile();
    term.buf.lines = [
      { text: "x".repeat(188) + " https://exam", wrapped: false },
      { text: "ple.com/p done", wrapped: true },
    ];
    // cols = 201: the first row is 201 wide once padded.
    const got: Array<Array<Record<string, unknown>> | undefined> = [];
    term.linkProvider!.provideLinks(2, (l) => got.push(l));
    expect(got[0]).toBeDefined();
    const link = got[0]![0] as { text: string; activate(e: Partial<MouseEvent>, t: string): void };
    expect(link.text).toBe("https://example.com/p");
    link.activate({ ctrlKey: false, metaKey: false, detail: 1, clientX: 0, clientY: 0 }, link.text);
    await new Promise((r) => setTimeout(r, LINK_DEFER_MS + 40));
    expect(open).toHaveBeenCalledWith("https://example.com/p", "_blank", "noopener,noreferrer");
    open.mockClear();
    link.activate({ ctrlKey: true }, link.text);
    expect(open).toHaveBeenCalledWith("https://example.com/p", "_blank", "noopener,noreferrer");
    const none: Array<unknown> = [];
    term.buf.lines = [{ text: "no links here", wrapped: false }];
    term.linkProvider!.provideLinks(1, (l) => none.push(l));
    expect(none).toEqual([undefined]);
    open.mockRestore();
  });
});

describe("FUPHONELINKS desktop link hint", () => {
  it("hovering a link says how to open it and leaving clears the hint", async () => {
    await mountPanel();
    const term = await profile();
    term.buf.lines = [{ text: "go https://a.dev/x now", wrapped: false }];
    const got: Array<Array<Record<string, unknown>> | undefined> = [];
    term.linkProvider!.provideLinks(1, (l) => got.push(l));
    const link = got[0]![0] as { text: string; hover(e: unknown, t: string): void; leave(e: unknown, t: string): void };
    const el = (term as unknown as { element: HTMLElement }).element;
    expect(el.title).toBe("");
    link.hover({}, link.text);
    expect(el.title).toBe("Click to open (Ctrl+click also works)");
    link.leave({}, link.text);
    expect(el.title).toBe("");
    mouseMode.v = "any";
    try {
      link.hover({}, link.text);
      expect(el.title).toBe("Ctrl+click to open");
    } finally {
      mouseMode.v = "none";
    }
  });
});

describe("TERMURLCLICK plain click opens a link", () => {
  type Act = (e: Partial<MouseEvent>, t: string) => void;
  let openSpy: { mockRestore(): void } | null = null;
  async function setup(): Promise<{ term: FakeTermInst; el: HTMLElement; activate: Act; open: ReturnType<typeof vi.fn> }> {
    const open = vi.spyOn(window, "open").mockImplementation(() => null);
    openSpy = open;
    await mountPanel();
    const term = await profile();
    term.buf.lines = [{ text: "go https://a.dev/x now", wrapped: false }];
    const got: Array<Array<Record<string, unknown>> | undefined> = [];
    term.linkProvider!.provideLinks(1, (l) => got.push(l));
    const link = got[0]![0] as { activate: Act };
    // Mounting needs real timers; the deferral under test runs on a fake clock from here on.
    vi.useFakeTimers();
    return { term, el: (term as unknown as { element: HTMLElement }).element, activate: link.activate, open: open as unknown as ReturnType<typeof vi.fn> };
  }
  const click = { ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, detail: 1, clientX: 10, clientY: 10 };
  const down = (el: HTMLElement, x = 10, y = 10, button = 0): void => {
    // On a child, so the listener must be a capture one to run before a bubble handler below it.
    const target = el.querySelector(".xterm-screen") ?? el;
    target.dispatchEvent(new MouseEvent("mousedown", { clientX: x, clientY: y, button, bubbles: true }));
  };
  /** Run out the deferred plain-click open (LINK_DEFER_MS) on the fake clock. */
  const wait = async (): Promise<void> => {
    act(() => {
      vi.advanceTimersByTime(LINK_DEFER_MS);
    });
  };
  afterEach(() => {
    vi.useRealTimers();
    mouseMode.v = "none";
    openSpy?.mockRestore();
    openSpy = null;
  });

  it("a still click opens with noopener,noreferrer", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate(click, "https://a.dev/x");
    expect(open).not.toHaveBeenCalled();
    await wait();
    expect(open).toHaveBeenCalledWith("https://a.dev/x", "_blank", "noopener,noreferrer");
  });

  it("a drag (press at 10,10, release at 30,10) does not open", async () => {
    const { el, activate, open } = await setup();
    down(el, 10, 10);
    el.dispatchEvent(new MouseEvent("mouseup", { clientX: 30, clientY: 10, bubbles: true }));
    activate({ ...click, clientX: 30 }, "https://a.dev/x");
    expect(open).not.toHaveBeenCalled();
  });

  it("a click while a selection existed at press does not open, even if xterm cleared it since", async () => {
    const { term, el, activate, open } = await setup();
    term.selection = "picked";
    down(el);
    term.selection = "";
    activate(click, "https://a.dev/x");
    expect(open).not.toHaveBeenCalled();
    // the next click, with nothing selected, opens
    down(el);
    activate(click, "https://a.dev/x");
    await wait();
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("a selection present at activate time does not open", async () => {
    const { term, el, activate, open } = await setup();
    down(el);
    term.selection = "now";
    activate(click, "https://a.dev/x");
    expect(open).not.toHaveBeenCalled();
  });

  it("a selection that appears during the deferral cancels the open", async () => {
    const { term, el, activate, open } = await setup();
    down(el);
    activate(click, "https://a.dev/x");
    act(() => {
      vi.advanceTimersByTime(LINK_DEFER_MS - 50);
    });
    term.selection = "picked meanwhile";
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("the open waits the full deferral, not less", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate(click, "https://a.dev/x");
    act(() => {
      vi.advanceTimersByTime(LINK_DEFER_MS - 1);
    });
    expect(open).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("double click, shift and alt do not open", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate({ ...click, detail: 2 }, "https://a.dev/x");
    activate({ ...click, shiftKey: true }, "https://a.dev/x");
    activate({ ...click, altKey: true }, "https://a.dev/x");
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("with the application's mouse reporting on, a plain click does not open but Ctrl and Cmd do", async () => {
    const { el, activate, open } = await setup();
    mouseMode.v = "vt200";
    down(el);
    activate(click, "https://a.dev/x");
    await wait();
    expect(open).not.toHaveBeenCalled();
    activate({ ...click, ctrlKey: true }, "https://a.dev/x");
    activate({ ...click, metaKey: true }, "https://a.dev/x");
    expect(open).toHaveBeenCalledTimes(2);
  });

  it("a non-http scheme never opens", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate(click, "javascript:alert(1)");
    activate({ ...click, ctrlKey: true }, "ftp://x.dev/a");
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("a right-button press does not move the recorded press point", async () => {
    const { el, activate, open } = await setup();
    down(el, 10, 10);
    down(el, 200, 200, 2);
    activate(click, "https://a.dev/x");
    await wait();
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("a real double-click sequence opens nothing: the second press cancels the deferred open", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate(click, "https://a.dev/x");
    down(el);
    activate({ ...click, detail: 2 }, "https://a.dev/x");
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("the press is read in the capture phase: a bubble handler below that clears the selection runs too late", async () => {
    const { term, el, activate, open } = await setup();
    el.querySelector(".xterm-screen")!.addEventListener("mousedown", () => {
      term.selection = "";
    });
    term.selection = "picked";
    down(el);
    activate(click, "https://a.dev/x");
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("unmounting removes the capture-phase press listener", async () => {
    const { el } = await setup();
    const removed = vi.spyOn(el, "removeEventListener");
    act(() => root!.unmount());
    root = null;
    expect(removed).toHaveBeenCalledWith("mousedown", expect.any(Function), true);
  });

  it("unmounting cancels a pending open", async () => {
    const { el, activate, open } = await setup();
    down(el);
    activate(click, "https://a.dev/x");
    act(() => root!.unmount());
    root = null;
    await wait();
    expect(open).not.toHaveBeenCalled();
  });
});

describe("Jump to latest", () => {
  it("shows only while the view is scrolled up, and jumps to the bottom", async () => {
    await mountPanel();
    const term = await profile();
    expect(q("kb-term-jump")).toBeNull();
    term.buf.baseY = 100;
    term.buf.viewportY = 20;
    act(() => term.scrollCbs.forEach((cb) => cb()));
    expect(q("kb-term-jump")).not.toBeNull();
    act(() => q("kb-term-jump")!.click());
    expect(term.scrollToBottom).toHaveBeenCalled();
    term.buf.viewportY = 100;
    act(() => term.scrollCbs.forEach((cb) => cb()));
    expect(q("kb-term-jump")).toBeNull();
  });
});

describe("find", () => {
  it("SEARCH: opens with the text a search hit handed to this terminal, and only then", async () => {
    offerFind("ffff0000", "needle");
    await mountPanel();
    expect(q("kb-term-find-input")).toBeNull();
    expect(takeFind("ffff0000")).toBe("needle");
    act(() => root!.unmount());
    host!.remove();

    offerFind("abcd1234", "needle");
    await mountPanel();
    const input = q("kb-term-find-input") as HTMLInputElement;
    expect(input.value).toBe("needle");
    expect(takeFind("abcd1234")).toBeNull();
  });

  it("a new query starts from the first match, not from the previous hit", async () => {
    await mountPanel();
    const term = await profile();
    term.buf.lines = [{ text: "alpha one", wrapped: false }, { text: "beta two", wrapped: false }, { text: "alpha three", wrapped: false }];
    act(() => q("kb-term-find-toggle")!.click());
    const input = q("kb-term-find-input") as HTMLInputElement;
    const setValue = (v: string): void => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      act(() => {
        setter.call(input, v);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    const enter = (): void => act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    setValue("alpha");
    enter();
    enter();
    expect(term.select).toHaveBeenLastCalledWith(0, 2, 5);
    // Fresh query "a": from the top the first hit is line 0 col 0. A cursor left at the
    // previous hit (line 2, col 0) would continue to line 2 col 4 instead.
    setValue("a");
    enter();
    expect(term.select).toHaveBeenLastCalledWith(0, 0, 1);
    expect(text("kb-term-find-note")).toBe("5 matches");
  });

  it("with scrollback the hit's own row is selected, and brought on screen only when it is not there, wherever the terminal is scrolled", async () => {
    await mountPanel();
    const term = await profile();
    // 200 rows of scrollback over the 48 on screen; one hit far up, two on the last screen.
    const HITS = [20, 210, 240];
    term.buf.lines = Array.from({ length: 248 }, (_, y) => ({ text: HITS.includes(y) ? "  needle" : "hay", wrapped: false }));
    term.buf.baseY = 200;
    const scrollLines = vi.fn((n: number) => {
      term.buf.viewportY += n;
    });
    Object.assign(term, { scrollLines });
    act(() => q("kb-term-find-toggle")!.click());
    const input = q("kb-term-find-input") as HTMLInputElement;
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "needle");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const next = (from: number): { row: unknown; top: number; scrolled: number } => {
      term.buf.viewportY = from;
      scrollLines.mockClear();
      act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
      return { row: term.select.mock.lastCall, top: term.buf.viewportY, scrolled: scrollLines.mock.calls.length };
    };
    // At the bottom, the hit above the screen: it comes to the middle, or as near as the top lets it.
    expect(next(200)).toEqual({ row: [2, 20, 6], top: 0, scrolled: 1 });
    // Scrolled up, the hit on the last screen: the terminal goes down to it, no further than its end.
    expect(next(0)).toEqual({ row: [2, 210, 6], top: 186, scrolled: 1 });
    // On screen already: nothing moves.
    expect(next(200)).toEqual({ row: [2, 240, 6], top: 200, scrolled: 0 });
    expect(next(10)).toEqual({ row: [2, 20, 6], top: 10, scrolled: 0 });
  });

  it("closing Find returns focus to the Find icon that opened it, not to the terminal", async () => {
    await mountPanel();
    const term = await profile();
    act(() => q("kb-term-find-toggle")!.click());
    const input = q("kb-term-find-input")!;
    term.focus.mockClear();
    act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(q("kb-term-find-input")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-find-toggle"));
    expect(term.focus).not.toHaveBeenCalled();
  });

  it("closing Find with its icon folded out of the bar returns focus to More, where its row is", async () => {
    await mountPanel();
    const term = await profile();
    act(() => q("kb-term-find-toggle")!.click());
    // What a folded (not drawn) icon does in a browser: focus() is a no-op.
    q("kb-term-find-toggle")!.focus = () => {};
    term.focus.mockClear();
    act(() => q("kb-term-find-close")!.click());
    expect(q("kb-term-find-input")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-more"));
    expect(term.focus).not.toHaveBeenCalled();
  });
});

describe("full screen", () => {
  it("the overlay: the button toggles the cover and its label, and an Escape reaches the agent and leaves it open", async () => {
    await mountPanel();
    const term = await profile();
    const panel = q("kb-terminal")!;
    const label = (): string | null => q("kb-term-fullscreen")!.getAttribute("aria-label");
    expect(label()).toBe("Full screen");
    expect(text("kb-term-fullscreen")).toBe("");
    await act(async () => q("kb-term-fullscreen")!.click());
    await settle(2);
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    expect(label()).toBe("Exit full screen");
    expect(term.focus).toHaveBeenCalled();
    // A React re-render of the panel's className (the focus chip, the idle state) must not end it.
    act(() => host!.querySelector("[data-kb-term]")!.dispatchEvent(new FocusEvent("focusin", { bubbles: true })));
    expect(panel.className).toContain("kb-term--typing");
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    // Escape: xterm's own key path (the handler lets it through) -> onData -> the session's input.
    const esc = keyEv({ key: "Escape" });
    expect(term.keyHandler!(esc)).toBe(true);
    term.onDataCb!("\u001b");
    expect(sendInputMock).toHaveBeenCalledWith("\u001b");
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      host!.querySelector("[data-kb-term]")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    await act(async () => q("kb-term-fullscreen")!.click());
    await settle(2);
    expect(panel.hasAttribute("data-kb-cover")).toBe(false);
  });

  it("while the stream is not live, full screen refits the font only (bounds min 8, max 28) and sends no take-size or resize", async () => {
    box = { w: 2800, h: 1500 };
    await mountPanel();
    const term = await profile();
    // inline: clamped to 20
    expect(term.options.fontSize).toBe(20);
    await act(async () => q("kb-term-fullscreen")!.click());
    await new Promise((r) => setTimeout(r, 150));
    await settle(2);
    // 2800 / (0.6 * 201) = 23.2, 1500 / (1.32 * 48) = 23.67
    expect(term.options.fontSize).toBe(23);
    expect(rig.calls).toHaveLength(0);
  });

  it("on a live stream, entering full screen takes the grid for the full-screen box and leaving takes it for the normal box", async () => {
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    const takes = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json);
    // The panel now fills the screen.
    box = { w: 2800, h: 1500 };
    await act(async () => q("kb-term-fullscreen")!.click());
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    // 2800 / (0.6 * 14) and 1500 / (1.32 * 14)
    expect(takes()).toEqual([{ cols: 333, rows: 81, viewer: "ws-viewer00001" }]);
    expect(text("kb-term-status")).toBe("Grid set to 333x81.");
    expect(confirmMock).not.toHaveBeenCalled();
    // Back to the page's box.
    box = { w: 1400, h: 800 };
    await act(async () => q("kb-term-fullscreen")!.click());
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(takes()).toEqual([
      { cols: 333, rows: 81, viewer: "ws-viewer00001" },
      { cols: 166, rows: 43, viewer: "ws-viewer00001" },
    ]);
    expect(rig.urls().every((u) => u.endsWith("/take-size"))).toBe(true);
  });

  describe("Close from full screen", () => {
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    const takes = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json);
    const onClose = vi.fn();
    let sentWhenClosed = -1;

    // The presses on Close are not awaited: the wait for the inline box is a timer, which on a slow machine would be over
    // before the next line.
    async function mountClosable(): Promise<void> {
      sentWhenClosed = -1;
      onClose.mockReset();
      onClose.mockImplementation(() => {
        sentWhenClosed = takes().length;
      });
      host = document.createElement("div");
      document.body.appendChild(host);
      root = createRoot(host);
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <TerminalPanel termId="abcd1234" sid="s1" harness="omp" onClose={onClose} />
          </QueryClientProvider>,
        ),
      );
      await settle(4);
      await profile();
      act(() => lastSession!.callbacks.onState(live));
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    }
    async function enterFull(): Promise<void> {
      box = { w: 2800, h: 1500 };
      await act(async () => q("kb-term-fullscreen")!.click());
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      expect(takes()).toEqual([{ cols: 333, rows: 81, viewer: "ws-viewer00001" }]);
    }

    it("hands the page's grid back: the leaving take is sent, then the panel closes", async () => {
      await mountClosable();
      await enterFull();
      // Close is a row of More there.
      expect(q("kb-term-close")).toBeNull();
      openMore();
      // The page's box again, as soon as full screen is left.
      box = { w: 1400, h: 800 };
      act(() => q("kb-term-more-close")!.click());
      // Not closed in the click: the inline box has to be measured first.
      expect(onClose).not.toHaveBeenCalled();
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      expect(takes()).toEqual([
        { cols: 333, rows: 81, viewer: "ws-viewer00001" },
        { cols: 166, rows: 43, viewer: "ws-viewer00001" },
      ]);
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(sentWhenClosed).toBe(2);
    });

    it("a second press on Close while the first is waiting does not close at once: the leaving take still goes out, and the panel closes once", async () => {
      await mountClosable();
      await enterFull();
      openMore();
      box = { w: 1400, h: 800 };
      act(() => q("kb-term-more-close")!.click());
      // Full screen is off now; the close is waiting for the inline box.
      act(() => q("kb-term-close")!.click());
      expect(onClose).not.toHaveBeenCalled();
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      expect(takes()).toEqual([
        { cols: 333, rows: 81, viewer: "ws-viewer00001" },
        { cols: 166, rows: 43, viewer: "ws-viewer00001" },
      ]);
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(sentWhenClosed).toBe(2);
    });

    it("not in full screen: closes in the click and sends nothing", async () => {
      await mountClosable();
      // The first fit of an opened terminal has gone out.
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      const before = rig.calls.length;
      act(() => q("kb-term-close")!.click());
      expect(onClose).toHaveBeenCalledTimes(1);
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      expect(rig.calls).toHaveLength(before);
    });

    it("in full screen on a stream that is not live: closes in the click and sends nothing more", async () => {
      await mountClosable();
      await enterFull();
      act(() => lastSession!.callbacks.onState({ ...live, phase: "reconnecting", caption: "reconnecting in 1s" }));
      openMore();
      box = { w: 1400, h: 800 };
      act(() => q("kb-term-more-close")!.click());
      expect(onClose).toHaveBeenCalledTimes(1);
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
      expect(takes()).toHaveLength(1);
    });
  });

  it("a terminal launched from this window is fitted to it once when it first goes live; a reconnect does not fit it again", async () => {
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, started_unix: Math.floor(Date.now() / 1000) - 3 }];
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" fitOnOpen />
        </QueryClientProvider>,
      ),
    );
    await settle(4);
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    await new Promise((r) => setTimeout(r, 150));
    await settle(4);
    // Not live yet: nothing was sent.
    expect(rig.calls).toHaveLength(0);
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    // 1400 / (0.6 * 14) and 800 / (1.32 * 14)
    expect(rig.calls.map((c) => [c.url, c.json])).toEqual([["/api/terms/abcd1234/take-size", { cols: 166, rows: 43, viewer: "ws-viewer00001" }]]);
    act(() => lastSession!.callbacks.onState({ ...live, phase: "reconnecting", caption: "reconnecting in 1s" }));
    await settle(2);
    box = { w: 1900, h: 1000 };
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(rig.calls).toHaveLength(1);
  });

  it("a terminal that is merely opened follows the window once when it first goes live; a reconnect does not fit it again", async () => {
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, started_unix: Math.floor(Date.now() / 1000) - 5400 }];
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    await new Promise((r) => setTimeout(r, 150));
    await settle(4);
    expect(rig.calls).toHaveLength(0);
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(rig.calls.map((c) => [c.url, c.json])).toEqual([["/api/terms/abcd1234/take-size", { cols: 166, rows: 43, viewer: "ws-viewer00001" }]]);
    expect(confirmMock).not.toHaveBeenCalled();
    // The grid followed the window in silence.
    expect(text("kb-term-status")).toBe("");
    act(() => lastSession!.callbacks.onState({ ...live, phase: "reconnecting", caption: "reconnecting in 1s" }));
    await settle(2);
    box = { w: 1900, h: 1000 };
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(rig.calls).toHaveLength(1);
  });

  it("a list row for another grid size vouches for no owner: nothing is taken on it, and the row that names a local attach keeps it so", async () => {
    // The hub listed the terminal; a local attach then took the grid at another size. The cached row
    // still has the old size, and the stream shows the new one (201x48).
    rows = [{ id: "abcd1234", state: "working", cols: 100, rows: 30, grid_owner: null }];
    listIsOld();
    // The row a read brings: the live grid's size, held by the local attach.
    onListRead = () => {
      rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "local:77" }];
    };
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 300));
    await settle(4);
    // The first live read the list once before taking anything, and that row keeps the grid with its owner.
    expect(listReads).toBe(1);
    expect(rig.calls).toHaveLength(0);
    expect(text("kb-term-status")).toBe("");
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("the same stale row, once the refreshed one says the grid is free: the fit that waited goes out once", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 100, rows: 30, grid_owner: "local:77" }];
    listIsOld();
    onListRead = () => {
      rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    };
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    act(() => lastSession!.callbacks.onState(live));
    await new Promise((r) => setTimeout(r, 300));
    await settle(4);
    expect(rig.calls.map((c) => [c.url, c.json])).toEqual([["/api/terms/abcd1234/take-size", { cols: 166, rows: 43, viewer: "ws-viewer00001" }]]);
  });

  describe("a take that follows reads the list again first", () => {
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    const takes = (): unknown[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json);
    const resizeTo = async (w: number, h: number): Promise<void> => {
      box = { w, h };
      act(() => {
        window.dispatchEvent(new Event("resize"));
        roCallbacks.forEach((cb) => cb());
      });
      await new Promise((r) => setTimeout(r, 500));
      await settle(6);
    };
    const row = (grid: { cols: number; rows: number }, owner: string): Partial<TermRow> => ({ id: "abcd1234", state: "working", ...grid, grid_owner: owner });
    /**
     * A live panel whose grid the web owns and which fits its box: the stream and the list follow
     * each take until a resize of the window plans the grid the session already has. Returns it.
     */
    async function fitted(): Promise<{ cols: number; rows: number }> {
      let grid = { cols: 201, rows: 48 };
      rows = [row(grid, "kb-term")];
      // The cell the plan estimates is the one the fake terminal draws (8 x 18 px at 14 px).
      probe.cellW = 8 / 14;
      probe.cellH = 18 / 14;
      // This window read the list long before it opened the terminal.
      listIsOld();
      await mountPanel();
      await profile();
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
      act(() => lastSession!.callbacks.onState(live));
      await new Promise((r) => setTimeout(r, 300));
      await settle(4);
      for (let i = 0; i < 5; i += 1) {
        const sent = takes().length;
        if (i > 0) await resizeTo(box.w, box.h);
        if (i > 0 && takes().length === sent) return grid;
        const last = takes().at(-1) as { cols: number; rows: number } | undefined;
        if (last === undefined) continue;
        grid = { cols: last.cols, rows: last.rows };
        rows = [row(grid, "kb-term")];
        act(() => lastSession!.sink.resize(grid.cols, grid.rows));
        await new Promise((r) => setTimeout(r, 300));
        await settle(4);
      }
      throw new Error("the grid never came to rest: " + JSON.stringify(takes()) + " reads " + listReads);
    }

    it("the web released and a local attach took the same size (no resize, no row that disagrees): a window resize reads the list and leaves the grid alone", async () => {
      const grid = await fitted();
      const reads = listReads;
      const sent = takes().length;
      // What the list says by now, and what a read brings; this window was told nothing.
      onListRead = () => {
        rows = [row(grid, "local:77")];
      };
      await resizeTo(1000, 700);
      expect(listReads).toBe(reads + 1);
      expect(takes()).toHaveLength(sent);
      expect(text("kb-term-status")).toBe("");
      expect(confirmMock).not.toHaveBeenCalled();
    });

    it("the same resize while the list still gives the grid to the web: the list is read, then one take goes out", async () => {
      await fitted();
      const reads = listReads;
      const sent = takes().length;
      const order: string[] = [];
      onListRead = () => order.push(`read with ${takes().length - sent} sent`);
      await resizeTo(1000, 700);
      expect(takes()).toHaveLength(sent + 1);
      // The read came before the take (the take's own refresh of the list comes after it).
      expect(listReads).toBeGreaterThan(reads);
      expect(order[0]).toBe("read with 0 sent");
      expect(text("kb-term-status")).toBe("");
    });

    it("a resize the grid already fits reads nothing", async () => {
      await fitted();
      const reads = listReads;
      const sent = takes().length;
      await resizeTo(box.w, box.h);
      expect(listReads).toBe(reads);
      expect(takes()).toHaveLength(sent);
    });
  });

  it("an opened terminal whose grid a local attach holds is left alone, and nothing is said", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "local:7" }];
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(rig.calls).toHaveLength(0);
    expect(text("kb-term-status")).toBe("");
  });

  it("a grid owned by another kind of client is not taken by full screen: no confirm, one sentence", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "desk-1" }];
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    box = { w: 2800, h: 1500 };
    await act(async () => q("kb-term-fullscreen")!.click());
    await new Promise((r) => setTimeout(r, 200));
    await settle(4);
    expect(rig.calls).toHaveLength(0);
    expect(confirmMock).not.toHaveBeenCalled();
    expect(text("kb-term-status")).toBe("The grid is owned by desk-1; Fit to window takes it.");
  });

  it("Hide bar is a row of More in full screen only; each change of it takes the grid once, and the bar coming over the text takes none", async () => {
    await mountPanel();
    await profile();
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
    const takes = (): number => rig.calls.filter((c) => c.url.endsWith("/take-size")).length;
    const rest = async (): Promise<void> => {
      await new Promise((r) => setTimeout(r, 200));
      await settle(4);
    };
    openMore();
    expect(q("kb-term-more-hide-bar")).toBeNull();
    expect(q("kb-term-more-close")).toBeNull();
    box = { w: 2800, h: 1500 };
    await act(async () => q("kb-term-more-fullscreen")!.click());
    await rest();
    const entered = takes();
    openMore();
    expect(q("kb-term-more-hide-bar")!.getAttribute("role")).toBe("menuitemcheckbox");
    expect(q("kb-term-more-hide-bar")!.getAttribute("aria-checked")).toBe("false");
    box = { w: 2800, h: 1526 };
    act(() => q("kb-term-more-hide-bar")!.click());
    (document.activeElement as HTMLElement).blur();
    await rest();
    expect(takes()).toBe(entered + 1);
    expect(q("kb-term-bar")!.hasAttribute("data-hide")).toBe(true);
    // Over the text and away again: no take.
    act(() => q("kb-term-more")!.focus());
    expect(q("kb-term-bar")!.dataset.hide).toBe("shown");
    act(() => q("kb-term-more")!.blur());
    await new Promise((r) => setTimeout(r, 400));
    await settle(4);
    expect(q("kb-term-bar")!.dataset.hide).toBe("away");
    expect(takes()).toBe(entered + 1);
    openMore();
    expect(q("kb-term-more-hide-bar")!.getAttribute("aria-checked")).toBe("true");
    box = { w: 2800, h: 1500 };
    act(() => q("kb-term-more-hide-bar")!.click());
    await rest();
    expect(takes()).toBe(entered + 2);
    expect(q("kb-term-bar")!.hasAttribute("data-hide")).toBe(false);
  });

  it("closing the panel leaves full screen; so does unmounting it", async () => {
    await mountPanel();
    await profile();
    const panel = q("kb-terminal")!;
    await act(async () => q("kb-term-fullscreen")!.click());
    await settle(2);
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    expect(pageFullscreen().on).toBe(true);
    act(() => root!.unmount());
    expect(pageFullscreen().on).toBe(false);
    root = createRoot(host!);
  });

  it("another terminal in the panel keeps it: the panel is what covers the window", async () => {
    await mountPanel();
    await profile();
    const panel = q("kb-terminal")!;
    await act(async () => q("kb-term-fullscreen")!.click());
    await settle(2);
    act(() => root!.render(<QueryClientProvider client={new QueryClient()}><TerminalPanel termId="ffff0000" sid="s1" harness="omp" /></QueryClientProvider>));
    await settle(2);
    expect(q("kb-terminal")).toBe(panel);
    expect(panel.hasAttribute("data-kb-cover")).toBe(true);
    expect(q("kb-term-fullscreen")!.getAttribute("aria-label")).toBe("Exit full screen");
  });

  it("inside the page's frame it is the frame that covers: the panel says full screen, shows the key, and going away ends nothing", async () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const page = (id: string): void =>
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <FramedContext.Provider value={true}>
              <TerminalPanel key={id} termId={id} sid="s1" harness="omp" />
            </FramedContext.Provider>
          </QueryClientProvider>,
        ),
      );
    try {
      page("abcd1234");
      await settle(4);
      expect(q("kb-term-fullscreen")!.title).toBe("Full screen (Shift+F11)");
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(q("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(true);
      expect(q("kb-terminal")!.hasAttribute("data-kb-cover")).toBe(false);
      page("ffff0000");
      await settle(4);
      expect(q("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(true);
      expect(q("kb-term-fullscreen")!.title).toBe("Exit full screen (Shift+F11)");
    } finally {
      act(() => __resetPageFullscreen());
    }
  });

  it("the whole page's full screen is a row of More: the bar stays the page's, and the terminal's own can come over it", async () => {
    let shown: Element | null = null;
    const show = (el: Element | null): void => {
      shown = el;
      document.dispatchEvent(new Event("fullscreenchange"));
    };
    // What the browser can do is asked once: the tests before this one had none.
    act(() => __resetPageFullscreen());
    const html = document.documentElement as unknown as Record<string, unknown>;
    html.requestFullscreen = async () => show(document.documentElement);
    Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => shown });
    Object.defineProperty(document, "exitFullscreen", { configurable: true, value: async () => show(null) });
    Object.defineProperty(navigator, "keyboard", { configurable: true, value: { lock: async () => {}, unlock: () => {} } });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const row = (): HTMLElement => q("kb-term-more-fullscreen-whole")!;
    try {
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <FramedContext.Provider value={true}>
              <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
            </FramedContext.Provider>
          </QueryClientProvider>,
        ),
      );
      await settle(4);
      openMore();
      expect(row().textContent).toContain("Full screen with the panels");
      expect(row().title).toBe("Ctrl+Shift+F11");
      await act(async () => row().click());
      await settle(2);
      expect(pageFullscreen()).toMatchObject({ on: false, whole: true });
      expect(q("kb-terminal")!.hasAttribute("data-kb-term-fullscreen")).toBe(false);
      expect(q("kb-term-bar")!.hasAttribute("data-slim")).toBe(false);
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(q("kb-term-bar")!.hasAttribute("data-slim")).toBe(true);
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(pageFullscreen()).toMatchObject({ on: false, whole: true });
      openMore();
      expect(row().textContent).toContain("Exit full screen");
      await act(async () => row().click());
      await settle(2);
      expect(pageFullscreen()).toMatchObject({ on: false, whole: false });
    } finally {
      act(() => __resetPageFullscreen());
      delete html.requestFullscreen;
      for (const k of ["fullscreenElement", "exitFullscreen"]) Reflect.deleteProperty(document, k);
      Reflect.deleteProperty(navigator, "keyboard");
    }
  });
});

// ------------------------------------------------------- FUTERMPOLISH

describe("W1: the owner chip tells the truth after a grid change", () => {
  it("a list row of another size than the live grid is a stale snapshot: no suffix, never `free`", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    await mountPanel();
    await profile();
    expect(text("kb-term-grid")).toBe("201x48 · free");
    // Another client took 80x24; the list has not caught up.
    act(() => lastSession!.sink.resize(80, 24));
    expect(text("kb-term-grid")).toBe("80x24");
    // The refetch lands: the row now matches and names the owner.
    rows = [{ id: "abcd1234", state: "working", cols: 80, rows: 24, grid_owner: "kb-term" }];
    act(() => root!.render(<QueryClientProvider client={new QueryClient()}><TerminalPanel termId="abcd1234" sid="s1" harness="omp" /></QueryClientProvider>));
    expect(text("kb-term-grid")).toBe("80x24 · web");
  });

  it("a grid-change frame invalidates [\"terms\"] once, debounced, however many frames arrive", async () => {
    const spy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    await mountPanel();
    await profile();
    spy.mockClear();
    act(() => {
      lastSession!.sink.resize(80, 24);
      lastSession!.sink.resize(100, 30);
      lastSession!.sink.resize(120, 40);
    });
    expect(spy).not.toHaveBeenCalled();
    await new Promise((r) => setTimeout(r, 450));
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenCalledWith({ queryKey: ["terms"] });
    spy.mockRestore();
  });

  it("the end of the session invalidates [\"terms\"] once; no other phase does", async () => {
    const st = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    const spy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    const refreshes = () => spy.mock.calls.filter(([f]) => JSON.stringify(f?.queryKey) === '["terms"]').length;
    // Another client owns the grid: a live panel does not take it by itself, which would refresh the list too.
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "local:desk-1" }];
    await mountPanel();
    await profile();
    spy.mockClear();
    for (const phase of ["connecting", "live", "reconnecting", "sleeping", "expired", "blocked", "live"]) {
      act(() => lastSession!.callbacks.onState({ ...st, phase, caption: phase }));
    }
    await new Promise((r) => setTimeout(r, 450));
    expect(refreshes()).toBe(0);
    act(() => lastSession!.callbacks.onState({ ...st, phase: "ended", caption: "exited (code 1)", exitCode: 1 }));
    await new Promise((r) => setTimeout(r, 450));
    expect(refreshes()).toBe(1);
    // A later report of the same end asks for nothing more.
    act(() => lastSession!.callbacks.onState({ ...st, phase: "ended", caption: "exited (code 1)", exitCode: 1, applied: 9 }));
    await new Promise((r) => setTimeout(r, 450));
    expect(refreshes()).toBe(1);
    spy.mockRestore();
  });

  it("nothing refetches by itself: no resize frame, no invalidation (no polling)", async () => {
    const spy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    await mountPanel();
    await profile();
    spy.mockClear();
    await new Promise((r) => setTimeout(r, 450));
    expect(spy).not.toHaveBeenCalled();
    spy.mockRestore();
  });

  it("unmounting cancels the pending refetch", async () => {
    const spy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    await mountPanel();
    await profile();
    spy.mockClear();
    act(() => lastSession!.sink.resize(80, 24));
    act(() => root!.unmount());
    root = null;
    await new Promise((r) => setTimeout(r, 450));
    expect(spy).not.toHaveBeenCalled();
    spy.mockRestore();
  });
});

describe("W3: a grid change recomputes the font from scratch", () => {
  it("201x48 -> 80x24 -> 201x48 in the same box: the font follows the plan each way and Cropped follows the floor", async () => {
    box = { w: 1230, h: 576 };
    await mountPanel();
    const term = await profile();
    expect(term.options.fontSize).toBe(9);
    expect(q("kb-term-cropped")).toBeNull();
    act(() => lastSession!.sink.resize(80, 24));
    await settle(2);
    // byHeight: floor(576 / (24 * 1.32)) = 18; width allows more.
    expect(term.options.fontSize).toBe(18);
    expect(text("kb-term-font")).toBe("font 18px");
    expect(q("kb-term-cropped")).toBeNull();
    act(() => lastSession!.sink.resize(120, 40));
    await settle(2);
    // floor(576 / (40 * 1.32)) = 10 (the fresh-load value)
    expect(term.options.fontSize).toBe(10);
    expect(q("kb-term-cropped")).toBeNull();
    act(() => lastSession!.sink.resize(201, 48));
    await settle(2);
    expect(term.options.fontSize).toBe(9);
  });

  it("a narrow box crops at the floor and a smaller grid in it un-crops", async () => {
    box = { w: 800, h: 800 };
    await mountPanel();
    await profile();
    expect(q("kb-term-cropped")).not.toBeNull();
    act(() => lastSession!.sink.resize(100, 30));
    await settle(2);
    expect(q("kb-term-cropped")).toBeNull();
  });
});

describe("W4: a copy ends the selection", () => {
  it("the second Ctrl+C after a copy is ^C (left to xterm), not another copy", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await mountPanel();
    const term = await profile();
    term.selection = "picked text";
    expect(term.keyHandler!(keyEv({ ctrlKey: true }))).toBe(false);
    expect(writeText).toHaveBeenCalledTimes(1);
    await settle(3);
    expect(term.selection).toBe("");
    const second = keyEv({ ctrlKey: true });
    expect(term.keyHandler!(second)).toBe(true);
    expect(second.preventDefault).not.toHaveBeenCalled();
    expect(writeText).toHaveBeenCalledTimes(1);
  });

  it("Ctrl+Shift+C also ends the selection", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => {}) } });
    await mountPanel();
    const term = await profile();
    term.selection = "abc";
    term.keyHandler!(keyEv({ ctrlKey: true, shiftKey: true, key: "C" }));
    await settle(3);
    expect(term.selection).toBe("");
  });
});

describe("W2: the panel scrolls itself into view on open and before a Fit, never on a re-render", () => {
  /** The panel's top in the page's content (px). */
  const PANEL_AT = 500;
  let page: { top: number; behaviors: unknown[] };
  let origRect: typeof Element.prototype.getBoundingClientRect;

  // <body> is the page's scroller here: the panel's top in the window follows its offset.
  beforeEach(() => {
    page = { top: 0, behaviors: [] };
    document.body.style.overflowY = "auto";
    Object.defineProperties(document.body, {
      scrollHeight: { configurable: true, value: 3000 },
      clientHeight: { configurable: true, value: 800 },
      scrollTop: { configurable: true, get: () => page.top },
      scrollTo: {
        configurable: true,
        value: (o: { top: number; behavior: string }) => {
          page.top = o.top;
          page.behaviors.push(o.behavior);
        },
      },
    });
    origRect = Element.prototype.getBoundingClientRect;
    Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
      if (this.getAttribute("data-testid") !== "kb-terminal") return origRect.call(this);
      return new DOMRect(0, PANEL_AT - page.top, 800, 600);
    };
  });
  afterEach(() => {
    Element.prototype.getBoundingClientRect = origRect;
    document.body.style.overflowY = "";
    for (const k of ["scrollHeight", "clientHeight", "scrollTop", "scrollTo"]) delete (document.body as unknown as Record<string, unknown>)[k];
  });

  it("the page stands at the panel's top after the mount, and stays where the reader scrolls it on profile / state / resize frames", async () => {
    await mountPanel();
    expect(page.top).toBe(PANEL_AT);
    page.top = 120;
    await profile();
    act(() => lastSession!.sink.resize(80, 24));
    act(() => lastSession!.callbacks.onState({ phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null }));
    await settle(2);
    expect(page.top).toBe(120);
  });

  it("Fit to window has the page at the panel's top, with no animation, BEFORE it measures and posts", async () => {
    await mountPanel();
    await profile();
    page.top = 120;
    page.behaviors.length = 0;
    // The box the Fit measures is only this wide once the page is there.
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => (page.top === PANEL_AT ? 1400 : 700) });
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(page.top).toBe(PANEL_AT);
    expect(page.behaviors).toEqual(["auto"]);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    expect(rig.calls[0].json).toMatchObject({ cols: 166, rows: 43 });
  });
});

describe("FUTERMATTN attention hooks", () => {
  async function mountWith(onBell: () => void): Promise<FakeTermInst> {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" onBell={onBell} />
        </QueryClientProvider>,
      ),
    );
    await settle(4);
    return profile();
  }

  it("shows the program's OSC title as text, sanitized and capped", async () => {
    await mountPanel();
    const term = await profile();
    expect(q("kb-term-title")).toBeNull();
    act(() => term.titleCbs.forEach((cb) => cb("<img src=x onerror=alert(1)>\u202e " + "w".repeat(200))));
    const el = q("kb-term-title")!;
    expect(el.querySelector("img")).toBeNull();
    expect(el.textContent!.startsWith("<img src=x onerror=alert(1)>")).toBe(true);
    expect(el.textContent).not.toContain("\u202e");
    expect(el.textContent!.length).toBeLessThanOrEqual(60);
    act(() => term.titleCbs.forEach((cb) => cb("")));
    expect(q("kb-term-title")).toBeNull();
  });

  it("a BEL while the tab is hidden calls onBell; a BEL in a visible, focused terminal does not", async () => {
    const onBell = vi.fn();
    const term = await mountWith(onBell);
    const focusedEl = document.createElement("textarea");
    term.element!.appendChild(focusedEl);
    focusedEl.focus();
    const hf = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    act(() => term.bellCbs.forEach((cb) => cb()));
    hf.mockRestore();
    expect(onBell).not.toHaveBeenCalled();
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    try {
      act(() => term.bellCbs.forEach((cb) => cb()));
      expect(onBell).toHaveBeenCalledTimes(1);
    } finally {
      delete (document as unknown as Record<string, unknown>).hidden;
    }
  });

  it("a BEL while the window lost focus (tab visible, textarea still active) calls onBell", async () => {
    const onBell = vi.fn();
    const term = await mountWith(onBell);
    const focusedEl = document.createElement("textarea");
    term.element!.appendChild(focusedEl);
    focusedEl.focus();
    const spy = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    try {
      act(() => term.bellCbs.forEach((cb) => cb()));
      expect(onBell).toHaveBeenCalledTimes(1);
    } finally {
      spy.mockRestore();
    }
  });

  it("a BEL with focus elsewhere in the page calls onBell", async () => {
    const onBell = vi.fn();
    const term = await mountWith(onBell);
    const other = document.createElement("input");
    document.body.appendChild(other);
    other.focus();
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    try {
      act(() => term.bellCbs.forEach((cb) => cb()));
      expect(onBell).toHaveBeenCalledTimes(1);
    } finally {
      vi.restoreAllMocks();
    }
  });
});

// ------------------------------------------------------------ FUMINPANEL

const LIVE = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };

describe("FUMINPANEL: the panel's wiring to the session machine", () => {
  it("a socket close reaches the session with its code AND reason (the caption's input)", async () => {
    class FakeWs {
      static last: FakeWs | null = null;
      binaryType = "";
      onmessage: ((ev: unknown) => void) | null = null;
      onclose: ((ev: { code: number; reason: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      constructor(public url: string) {
        FakeWs.last = this;
      }
      send(): void {}
      close(): void {}
    }
    vi.stubGlobal("WebSocket", FakeWs);
    await mountPanel();
    const onClose = vi.fn();
    lastSession!.effects.openSocket("wss://x/ws", { onMessageBinary() {}, onMessageText() {}, onClose });
    FakeWs.last!.onclose!({ code: 1001, reason: "idle" });
    expect(onClose).toHaveBeenCalledWith(1001, "idle");
  });

  it("a visibilitychange reaches the session's setHidden (hidden, then visible)", async () => {
    await mountPanel();
    const desc = Object.getOwnPropertyDescriptor(document, "visibilityState");
    try {
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
      document.dispatchEvent(new Event("visibilitychange"));
      expect(setHiddenMock).toHaveBeenLastCalledWith(true);
      Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
      document.dispatchEvent(new Event("visibilitychange"));
      expect(setHiddenMock).toHaveBeenLastCalledWith(false);
    } finally {
      if (desc) Object.defineProperty(document, "visibilityState", desc);
      else delete (document as unknown as Record<string, unknown>).visibilityState;
    }
  });

  const minted = (): number => rig.urls().filter((u) => u.endsWith("/api/terms/abcd1234/ticket")).length;

  it("TERMPERF: the session's mint spends the ticket pre-minted for this terminal, then mints its own", async () => {
    ahead.on = true;
    rig.reply(200, { ticket: "pre-minted", expires_in: 30, term: "abcd1234" });
    premintTicket("abcd1234");
    await mountPanel();
    expect(minted()).toBe(1);
    expect((await lastSession!.effects.mintTicket("abcd1234")).ticket).toBe("pre-minted");
    expect(minted()).toBe(1);
    rig.reply(200, { ticket: "own", expires_in: 30, term: "abcd1234" });
    expect((await lastSession!.effects.mintTicket("abcd1234")).ticket).toBe("own");
    expect(minted()).toBe(2);
  });

  it("the ticket is asked for while the fonts still load; no connection starts before they are in, and it spends that ticket", async () => {
    ahead.on = true;
    let loaded: (inTime: boolean) => void = () => {};
    gate = { ready: new Promise((r) => (loaded = r)), done: new Promise(() => undefined) };
    rig.reply(200, { ticket: "early", expires_in: 30, term: "abcd1234" });
    await mountPanel();
    expect(minted()).toBe(1);
    expect(sessionStart).not.toHaveBeenCalled();
    loaded(true);
    await settle(4);
    expect(sessionStart).toHaveBeenCalledTimes(1);
    expect((await lastSession!.effects.mintTicket("abcd1234")).ticket).toBe("early");
    expect(minted()).toBe(1);
  });

  it("a refused early ticket is the connection's answer: the daemon is not asked twice", async () => {
    ahead.on = true;
    rig.reply(404);
    await mountPanel();
    await expect(lastSession!.effects.mintTicket("abcd1234")).rejects.toMatchObject({ status: 404 });
    expect(minted()).toBe(1);
  });
});

describe("TERMPERF: a stream message does not render the panel", () => {
  const view = (): HTMLElement => host!.querySelector<HTMLElement>("[data-kb-term]")!;
  const offset = (): string | null => view().getAttribute("data-kb-term-offset");

  it("states that differ only in the applied offset render the header zero times; the host shows the last offset", async () => {
    await mountPanel();
    await profile();
    expect(offset()).toBe("0");
    act(() => lastSession!.callbacks.onState(LIVE));
    const before = headerRenders.n;
    for (let i = 1; i <= 50; i += 1) act(() => lastSession!.callbacks.onState({ ...LIVE, applied: i * 4096 }));
    expect(offset()).toBe(String(50 * 4096));
    expect(headerRenders.n).toBe(before);
  });

  it("a state that changes what the panel shows still renders, and the offset stays the newest one through it", async () => {
    await mountPanel();
    const term = await profile();
    act(() => lastSession!.callbacks.onState(LIVE));
    act(() => lastSession!.callbacks.onState({ ...LIVE, applied: 900 }));
    const before = headerRenders.n;
    // A gap: the counter moves and the offset goes BACK to a value the panel rendered before.
    act(() => lastSession!.callbacks.onState({ ...LIVE, applied: 0, gaps: 1 }));
    expect(headerRenders.n).toBeGreaterThan(before);
    expect(view().getAttribute("data-kb-term-gaps")).toBe("1");
    expect(offset()).toBe("0");
    // A rendered change and a newer offset in the same tick: the render must not bring the older offset back.
    act(() => {
      lastSession!.callbacks.onState({ ...LIVE, applied: 100, gaps: 2 });
      lastSession!.callbacks.onState({ ...LIVE, applied: 200, gaps: 2 });
    });
    expect(view().getAttribute("data-kb-term-gaps")).toBe("2");
    expect(offset()).toBe("200");
    // A render for another reason (the program's title) leaves it alone.
    act(() => term.titleCbs.forEach((cb) => cb("build")));
    expect(text("kb-term-title")).toBe("build");
    expect(offset()).toBe("200");
  });
});

describe("FUMINPANEL: the program title belongs to one live connection", () => {
  it("is cleared when the session leaves live (reconnecting) and is not resurrected", async () => {
    await mountPanel();
    const term = await profile();
    act(() => lastSession!.callbacks.onState(LIVE));
    act(() => term.titleCbs.forEach((cb) => cb("build running")));
    expect(text("kb-term-title")).toBe("build running");
    act(() => lastSession!.callbacks.onState({ ...LIVE, phase: "reconnecting", caption: "reconnecting in 1s" }));
    expect(q("kb-term-title")).toBeNull();
  });

  it("a title that arrives while live stays through further live state updates", async () => {
    await mountPanel();
    const term = await profile();
    act(() => lastSession!.callbacks.onState(LIVE));
    act(() => term.titleCbs.forEach((cb) => cb("steady")));
    act(() => lastSession!.callbacks.onState({ ...LIVE, applied: 5 }));
    expect(text("kb-term-title")).toBe("steady");
  });
});

describe("FUMINPANEL: copy clears the selection only after the clipboard write succeeded", () => {
  it("keeps the selection while the write is pending, clears it once it resolves", async () => {
    let resolve!: () => void;
    const writeText = vi.fn(() => new Promise<void>((r) => (resolve = r)));
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await mountPanel();
    const term = await profile();
    term.selection = "picked";
    term.keyHandler!(keyEv({ ctrlKey: true }));
    await settle(2);
    expect(writeText).toHaveBeenCalledWith("picked");
    expect(term.selection).toBe("picked");
    resolve();
    await settle(3);
    expect(term.selection).toBe("");
  });

  it("a rejected write keeps the selection and says so (toast.err)", async () => {
    const { toast } = await import("../lib/toast");
    vi.mocked(toast.err).mockClear();
    const writeText = vi.fn(async () => {
      throw new Error("denied");
    });
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await mountPanel();
    const term = await profile();
    term.selection = "picked";
    term.keyHandler!(keyEv({ ctrlKey: true }));
    await settle(3);
    expect(term.selection).toBe("picked");
    expect(toast.err).toHaveBeenCalledTimes(1);
  });
});

describe("FUMINPANEL: a font or grid change tells the picture layer", () => {
  it("notifies the gfx layer when a fit result changes the font, and not on an unchanged result", async () => {
    await mountPanel();
    await profile();
    expect(gfxMetrics).toHaveBeenCalled();
    gfxMetrics.mockClear();
    // Same grid, same box: a refit keeps the font, nothing moved.
    act(() => roCallbacks.forEach((cb) => cb()));
    await new Promise((r) => setTimeout(r, 150));
    await settle(2);
    expect(gfxMetrics).not.toHaveBeenCalled();
    // A smaller grid in the same box changes the font: the pictures must follow.
    act(() => lastSession!.sink.resize(80, 24));
    await new Promise((r) => setTimeout(r, 150));
    await settle(2);
    expect(gfxMetrics).toHaveBeenCalled();
  });
});

describe("FUMINPANEL: the full-screen font bounds", () => {
  it("never goes above 28 in a huge box and never below 8 (then Cropped) in a small one", async () => {
    box = { w: 9000, h: 4000 };
    await mountPanel();
    const term = await profile();
    await act(async () => q("kb-term-fullscreen")!.click());
    await new Promise((r) => setTimeout(r, 150));
    await settle(2);
    expect(term.options.fontSize).toBe(28);
    box = { w: 900, h: 400 };
    act(() => lastSession!.sink.resize(201, 48));
    act(() => roCallbacks.forEach((cb) => cb()));
    await new Promise((r) => setTimeout(r, 400));
    await settle(2);
    expect(term.options.fontSize).toBe(8);
    expect(q("kb-term-cropped")).not.toBeNull();
  });
});

// ------------------------------------------------------------------ BHEAD

describe("BHEAD: the header", () => {
  const status = { model: "opus", context_pct: 42, branch: "feat/x", permission_mode: "plan" };
  const liveRow = (over: Record<string, unknown> = {}) => ({ session_id: "s1", status, ...over });
  let props: Record<string, unknown> = {};

  function renderPanel(extra: Record<string, unknown> = {}): void {
    props = { ...props, ...extra };
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" {...props} />
        </QueryClientProvider>,
      ),
    );
  }
  async function mountWith(extra: Record<string, unknown> = {}): Promise<FakeTermInst> {
    props = {};
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    renderPanel(extra);
    await settle(4);
    return profile();
  }
  const chipIds = (): string[] =>
    Array.from(host!.querySelectorAll<HTMLElement>("[data-testid='kb-term-status-chips'] li")).map((e) => e.dataset.chip!);

  it("title is harness plus the cwd basename; state is a dot and the phase word", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, cwd: "/work/demo" }];
    await mountWith();
    expect(text("kb-term-harness")).toBe("omp");
    expect(text("kb-term-project")).toBe("demo");
    expect(q("kb-term-state")!.dataset.phase).toBe("connecting");
    act(() => lastSession!.callbacks.onState(LIVE));
    expect(q("kb-term-state")!.dataset.phase).toBe("live");
    // TERMUI: the state is a mark with its word; a live terminal that is not blocked says idle.
    expect(q("kb-term-state")!.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("idle");
    expect(text("kb-term-state")).toBe("idle");
  });

  it("chips render from the bound session's status and vanish when it is absent", async () => {
    liveRows = [liveRow()];
    await mountWith();
    expect(chipIds()).toEqual(["model", "context", "mode", "branch"]);
    expect(text("kb-term-status-chips")).toContain("ctx 42%");
    liveRows = [liveRow({ status: undefined })];
    renderPanel();
    expect(q("kb-term-status-chips")).toBeNull();
    liveRows = [liveRow({ status: { model: "opus" } })];
    renderPanel();
    expect(chipIds()).toEqual(["model"]);
  });

  it("FSR2: a full-screen terminal leads its chips with the renderer chip, even with no live status; a classic one has none", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, renderer: "fullscreen" }];
    await mountWith();
    expect(chipIds()).toEqual(["renderer"]);
    // The chip's value is its first text; what it is follows as visually hidden text.
    expect(host!.querySelector<HTMLElement>("[data-chip='renderer']")!.firstChild!.textContent).toBe("Own screen");
    liveRows = [liveRow()];
    renderPanel();
    expect(chipIds()).toEqual(["renderer", "model", "context", "mode", "branch"]);
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    renderPanel();
    expect(chipIds()).toEqual(["model", "context", "mode", "branch"]);
  });

  it("an unbound sid or another session's row shows no chips", async () => {
    liveRows = [liveRow({ session_id: "other" })];
    await mountWith();
    expect(q("kb-term-status-chips")).toBeNull();
    liveRows = [liveRow()];
    renderPanel({ sid: "" });
    expect(q("kb-term-status-chips")).toBeNull();
  });

  it("headerActions sit in their own slot before the pane verbs, in the bar", async () => {
    await mountWith({ headerActions: <button data-testid="x-palette">Cmd</button> });
    const actions = q("kb-term-actions")!;
    expect(actions.querySelector('[data-testid="x-palette"]')).not.toBeNull();
    const bar = q("kb-term-bar")!;
    expect(bar.contains(actions)).toBe(true);
    const find = q("kb-term-find-toggle")!;
    expect(actions.compareDocumentPosition(find) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(actions.compareDocumentPosition(q("kb-term-close")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("no actions slot without headerActions; secondary readouts live in More", async () => {
    await mountWith();
    expect(q("kb-term-actions")).toBeNull();
    // The readouts stay in the DOM (hidden) so they can be read without opening the menu; the menu shows
    // them as ONE line, and the bar's own verbs are not in the menu's readout container.
    const readouts = q("kb-term-readouts")!;
    expect(readouts.hidden).toBe(true);
    expect(readouts.contains(q("kb-term-grid"))).toBe(true);
    expect(readouts.contains(q("kb-term-input"))).toBe(true);
    expect(readouts.contains(q("kb-term-find-toggle"))).toBe(false);
    expect(q("kb-term-more-readouts")).toBeNull();
    openMore();
    expect(q("kb-term-more-readouts")!.textContent).toContain("click to type");
  });

  it("initialInput is pasted once, without Enter, only after live", async () => {
    const term = await mountWith({ initialInput: "hello\n" });
    expect(term.paste).not.toHaveBeenCalled();
    act(() => lastSession!.callbacks.onState(LIVE));
    expect(term.paste).toHaveBeenCalledTimes(1);
    expect(term.paste).toHaveBeenCalledWith("hello");
  });

  it("initialInput is never re-sent on reconnect, a re-render or a prop-identity change", async () => {
    const term = await mountWith({ initialInput: "hello" });
    act(() => lastSession!.callbacks.onState(LIVE));
    act(() => lastSession!.callbacks.onState({ ...LIVE, phase: "reconnecting", caption: "reconnecting" }));
    act(() => lastSession!.callbacks.onState(LIVE));
    renderPanel();
    renderPanel({ initialInput: "hel" + "lo", headerActions: <i /> });
    expect(term.paste).toHaveBeenCalledTimes(1);
  });

  it("an unmount and a fresh mount of the same terminal does not re-send it either", async () => {
    const term = await mountWith({ initialInput: "once" });
    act(() => lastSession!.callbacks.onState(LIVE));
    expect(term.paste).toHaveBeenCalledTimes(1);
    act(() => root!.unmount());
    host!.remove();
    // Not even once the terminal was let go of and is opened from nothing.
    clearPool();
    terms.length = 0;
    const again = await mountWith({ initialInput: "once" });
    act(() => lastSession!.callbacks.onState(LIVE));
    expect(again.paste).not.toHaveBeenCalled();
  });

  it("no initialInput means no paste", async () => {
    const term = await mountWith();
    act(() => lastSession!.callbacks.onState(LIVE));
    expect(term.paste).not.toHaveBeenCalled();
  });
});

describe("BSTATE: the state overlay", () => {
  const ST = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
  const set = (o: Record<string, unknown>): void => act(() => lastSession!.callbacks.onState({ ...ST, ...o }));
  const overlay = (): HTMLElement | null => q("kb-term-overlay");
  const view = (): HTMLElement => host!.querySelector<HTMLElement>("[data-kb-term]")!;
  const announce = (): string => text("kb-term-announce");

  it("first connect shows the connecting card; live removes the node", async () => {
    await mountPanel();
    expect(overlay()?.dataset.overlay).toBe("connecting");
    expect(overlay()!.textContent).toContain("Connecting");
    expect(q("kb-term-overlay-action")).toBeNull();
    set({});
    expect(overlay()).toBeNull();
  });

  it("reconnecting shows the scrim, the caption and Reconnect now, which kicks the session once", async () => {
    await mountPanel();
    await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting in 2s (offline)" });
    expect(overlay()?.dataset.overlay).toBe("reconnecting");
    expect(text("kb-term-overlay-detail")).toBe("reconnecting in 2s (offline)");
    act(() => q("kb-term-overlay-action")!.click());
    expect(kickMock).toHaveBeenCalledTimes(1);
    // The header keeps the raw phase (as data-phase), and the caption says what the mark cannot.
    expect(q("kb-term-state")!.dataset.phase).toBe("reconnecting");
  });

  it("a connecting phase after the stream was live is the reconnecting treatment, not the first-connect card", async () => {
    await mountPanel();
    set({});
    set({ phase: "connecting", caption: "connecting" });
    expect(overlay()?.dataset.overlay).toBe("reconnecting");
    expect(q("kb-term-overlay-action")).toBeNull();
  });

  it("reconnecting then live removes the overlay and never focuses the terminal", async () => {
    await mountPanel();
    const term = await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting" });
    set({});
    expect(overlay()).toBeNull();
    expect(term.focus).not.toHaveBeenCalled();
  });

  it("focus that sat on the overlay's button goes back to the terminal when the overlay goes away", async () => {
    await mountPanel();
    const term = await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting" });
    act(() => q("kb-term-overlay-action")!.focus());
    expect(term.focus).not.toHaveBeenCalled();
    set({});
    expect(term.focus).toHaveBeenCalledTimes(1);
  });

  it("ended shows the exit text and Back to terminals calls onClose", async () => {
    const onClose = vi.fn();
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" onClose={onClose} />
        </QueryClientProvider>,
      ),
    );
    await settle(4);
    set({});
    set({ phase: "ended", caption: "exited (code 4)", exitCode: 4 });
    expect(overlay()?.dataset.overlay).toBe("ended");
    expect(overlay()!.textContent).toContain("Session ended");
    expect(text("kb-term-overlay-detail")).toBe("exited with code 4");
    expect(q("kb-term-overlay-action")!.textContent).toBe("Back to terminals");
    act(() => q("kb-term-overlay-action")!.click());
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("blocked shows the reason; sleeping shows no overlay", async () => {
    await mountPanel();
    set({ phase: "blocked", caption: "blocked: width table unavailable", blockedReason: "width table unavailable" });
    expect(text("kb-term-overlay-detail")).toBe("width table unavailable");
    set({ phase: "sleeping", caption: "asleep" });
    expect(overlay()).toBeNull();
  });

  it("one polite announce region, mounted always, with a sentence per phase and Reconnected on recovery", async () => {
    await mountPanel();
    const region = q("kb-term-announce")!;
    expect(host!.querySelectorAll('[data-testid="kb-term-announce"]')).toHaveLength(1);
    expect(region.getAttribute("role")).toBe("status");
    expect(region.getAttribute("aria-live")).toBe("polite");
    expect(announce()).toBe("Connecting");
    set({});
    expect(q("kb-term-announce")).toBe(region);
    expect(announce()).toBe("");
    set({ phase: "reconnecting", caption: "reconnecting" });
    expect(announce()).toBe("Reconnecting");
    set({});
    expect(announce()).toBe("Reconnected");
    set({ phase: "ended", caption: "exited (code 1)", exitCode: 1 });
    expect(announce()).toBe("Session ended, exited with code 1");
    // The overlay itself carries no live region.
    expect(overlay()!.querySelector("[aria-live]")).toBeNull();
  });

  it("the pane's view is the same element with the same inline style in every phase (no remount, no resize)", async () => {
    await mountPanel();
    await profile();
    set({});
    const el = view();
    const style = el.getAttribute("style");
    for (const o of [
      { phase: "reconnecting", caption: "reconnecting" },
      { phase: "ended", caption: "exited", exitCode: 0 },
      {},
    ]) {
      set(o);
      expect(view()).toBe(el);
      expect(view().getAttribute("style")).toBe(style);
      expect(view().parentElement!.className).toBe("kb-term__pane");
      expect(view().hidden).toBe(false);
    }
  });

  it("the overlay sits inside the pane, beside the view, never inside the xterm host", async () => {
    await mountPanel();
    set({ phase: "reconnecting", caption: "reconnecting" });
    expect(overlay()!.parentElement).toBe(view().parentElement);
    expect(view().contains(overlay())).toBe(false);
  });

  it("the chip drops a stale owner when the stream leaves live", async () => {
    rows = [];
    await mountPanel();
    await profile();
    set({});
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(text("kb-term-grid")).toBe("201x48 · web");
    set({ phase: "reconnecting", caption: "reconnecting" });
    expect(text("kb-term-grid")).toBe("201x48");
    set({});
    expect(text("kb-term-grid")).toBe("201x48");
  });

  it("the chip drops a hinted owner when the grid size changes", async () => {
    rows = [];
    await mountPanel();
    await profile();
    set({});
    rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
    act(() => q("kb-term-fit")!.click());
    await settle(10);
    expect(text("kb-term-grid")).toBe("201x48 · web");
    act(() => lastSession!.sink.resize(100, 30));
    expect(text("kb-term-grid")).toBe("100x30");
  });
});

describe("BA11Y: accessibility", () => {
  const ST = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
  const set = (o: Record<string, unknown>): void => act(() => lastSession!.callbacks.onState({ ...ST, ...o }));

  it("the pane is a region named by harness and project, stable across phase and title changes", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, cwd: "/work/demo" }] as typeof rows;
    await mountPanel();
    const term = await profile();
    const pane = (): HTMLElement => host!.querySelector<HTMLElement>(".kb-term__pane")!;
    expect(pane().getAttribute("role")).toBe("region");
    expect(pane().getAttribute("aria-label")).toBe("omp terminal in demo");
    set({});
    act(() => term.titleCbs.forEach((cb) => cb("build running")));
    set({ phase: "reconnecting", caption: "reconnecting in 3s" });
    expect(pane().getAttribute("aria-label")).toBe("omp terminal in demo");
  });

  it("the More switch flips screenReaderMode on the same Terminal, persists, and a fresh mount starts with it", async () => {
    window.localStorage.removeItem("kb-term-screen-reader");
    await mountPanel();
    const term = await profile();
    set({});
    expect(term.options.screenReaderMode).toBe(false);
    openMore();
    const sw = q("kb-term-screen-reader")!;
    expect(sw.getAttribute("aria-checked")).toBe("false");
    const fetchesBefore = rig.calls?.length;
    const geomBefore = [term.cols, term.rows];
    const sentBefore = sendInputMock.mock.calls.length;
    const resizeBefore = term.resize.mock.calls.length;
    act(() => sw.click());
    expect(term.options.screenReaderMode).toBe(true);
    expect(window.localStorage.getItem("kb-term-screen-reader")).toBe("1");
    expect(terms.length).toBe(1);
    expect(term.resize.mock.calls.length).toBe(resizeBefore);
    expect(rig.calls?.length).toBe(fetchesBefore);
    pressRow("kb-term-screen-reader");
    expect(term.options.screenReaderMode).toBe(false);
    expect(terms.length).toBe(1);
    expect(window.localStorage.getItem("kb-term-screen-reader")).toBe("0");
    expect(rig.calls?.length).toBe(fetchesBefore);
    expect([term.cols, term.rows]).toEqual(geomBefore);
    expect(sendInputMock.mock.calls.length).toBe(sentBefore);
    expect(term.resize.mock.calls.length).toBe(resizeBefore);
    // A fresh mount reads the stored choice.
    pressRow("kb-term-screen-reader");
    act(() => root?.unmount());
    host?.remove();
    clearPool();
    terms.length = 0;
    await mountPanel();
    const again = await profile();
    expect(again.options.screenReaderMode).toBe(true);
    window.localStorage.removeItem("kb-term-screen-reader");
  });

  it("focus still on the overlay when it unmounts is handed back to the terminal exactly once", async () => {
    await mountPanel();
    const term = await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting" });
    act(() => q("kb-term-overlay-action")!.focus());
    term.focus.mockClear();
    set({});
    expect(term.focus).toHaveBeenCalledTimes(1);
  });

  it("focus blurred to nothing before the overlay unmounts is not handed back (onBlur clears the flag)", async () => {
    await mountPanel();
    const term = await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting" });
    const btn = q("kb-term-overlay-action")!;
    act(() => btn.focus());
    act(() => btn.blur());
    expect(document.activeElement === document.body || document.activeElement === null).toBe(true);
    term.focus.mockClear();
    set({});
    expect(term.focus).not.toHaveBeenCalled();
  });

  it("the overlay detail is the session caption, not a transient status", async () => {
    await mountPanel();
    await profile();
    set({});
    set({ phase: "reconnecting", caption: "reconnecting in 4s (offline)" });
    expect(text("kb-term-overlay-detail")).toBe("reconnecting in 4s (offline)");
  });
});

// ------------------------------------------------------------------ DK-TERM-A

describe("DK-TERM-A: the desktop title bar", () => {
  const LIVE_ST = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
  let props: Record<string, unknown> = {};

  function renderPanel(extra: Record<string, unknown> = {}): void {
    props = { ...props, ...extra };
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" {...props} />
        </QueryClientProvider>,
      ),
    );
  }
  async function mountWith(extra: Record<string, unknown> = {}): Promise<FakeTermInst> {
    props = {};
    await mountPanel();
    renderPanel(extra);
    return profile();
  }
  const bar = (): HTMLElement => q("kb-term-bar")!;
  const items = (): string[] =>
    Array.from(host!.querySelectorAll<HTMLElement>(".kb-menu__surface [role='menuitem'], .kb-menu__surface [role='menuitemcheckbox']")).map(
      (e) => e.dataset.testid ?? e.textContent ?? "",
    );

  it("TERMUI: every action of the bar is an icon button named by aria-label and title, with no text: Fit is one too", async () => {
    await mountWith();
    for (const [id, name] of [
      ["kb-term-bar-conversation", "Conversation"],
      ["kb-term-fit", "Fit to window"],
      ["kb-term-find-toggle", "Find"],
      ["kb-term-fullscreen", "Full screen"],
      ["kb-term-close", "Close"],
      ["kb-term-more", "More"],
    ] as const) {
      const b = q(id)!;
      expect(b.getAttribute("aria-label"), id).toBe(name);
      // The tooltip is the name, or starts with it (Conversation adds what it opens).
      expect(b.getAttribute("title")!.startsWith(name), id).toBe(true);
      expect(b.textContent, id).toBe("");
      expect(b.querySelector("svg"), id).not.toBeNull();
      expect(bar().contains(b), id).toBe(true);
    }
    // There is no Raw terminal control: the terminal's own scroll is always the raw one.
    expect(q("kb-term-bar-raw")).toBeNull();
    expect(q("kb-term-find-toggle")!.getAttribute("aria-pressed")).toBe("false");
    // No text button is left in the bar.
    expect(bar().querySelector(".kb-term__btn")).toBeNull();
  });

  it("TERMUI: the bar's groups, left to right, with what the panel offers by default", async () => {
    await mountWith({ onRequestEnd: () => {}, headerActions: <button data-testid="kb-term-commands-btn" data-bar-verb="commands" aria-label="Commands" /> });
    const groups = Object.fromEntries(
      Array.from(bar().querySelectorAll<HTMLElement>(".kb-term__tgroup")).map((g) => [
        g.dataset.group,
        Array.from(g.querySelectorAll("button")).map((b) => b.getAttribute("aria-label")),
      ]),
    );
    // The grid is not the web's (no Release), and no shell means no Panels.
    expect(groups).toEqual({
      view: ["Conversation"],
      grid: ["Fit to window"],
      text: ["Smaller text", "Larger text"],
      tools: ["Commands", "Find", "Expand output"],
      window: ["Full screen"],
      end: ["End"],
      tail: ["More", "Close"],
    });
  });

  it("TERMUI: Release grid joins the grid group only while the web owns the grid, like its menu row", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: "kb-term" }];
    await mountWith();
    const release = q("kb-term-release")!;
    expect(release.getAttribute("aria-label")).toBe("Release grid");
    expect(release.textContent).toBe("");
    expect(release.closest(".kb-term__tgroup")!.getAttribute("data-group")).toBe("grid");
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    renderPanel();
    expect(q("kb-term-release")).toBeNull();
  });

  it("TERMUI: the Conversation icon is disabled with the menu row's reason in a full-screen Claude, and live otherwise", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, renderer: "fullscreen" }];
    await mountWith({ harness: "claude" });
    const conv = (): HTMLButtonElement => q("kb-term-bar-conversation") as HTMLButtonElement;
    expect(conv().disabled).toBe(true);
    expect(conv().title).toBe("Conversation: Not available: Claude was started with its own full-screen renderer");
    expect(conv().getAttribute("aria-pressed")).toBe("false");
    // A full-screen omp keeps its prompt at the bottom of the screen: the view is offered.
    renderPanel({ harness: "omp" });
    expect(conv().disabled).toBe(false);
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    renderPanel();
    expect(conv().disabled).toBe(false);
    expect(conv().title).toBe("Conversation: Read the session as a conversation. The prompt stays under it.");
  });

  it("the Conversation icon says before the press that it takes the terminal's place, and only then", async () => {
    const show = vi.fn();
    await mountWith({ conversation: { show, first: true } });
    const conv = (): HTMLButtonElement => q("kb-term-bar-conversation") as HTMLButtonElement;
    expect(conv().title).toBe("Conversation: In place of the terminal");
    openMore();
    expect(q("kb-term-conversation")!.title).toBe("In place of the terminal");
    renderPanel({ conversation: { show, first: false } });
    expect(conv().title).toBe("Conversation: Read the session as a conversation. The prompt stays under it.");
    openMore();
    expect(q("kb-term-conversation")!.title).toBe("");
    // A row that cannot be pressed says why, not where it would have gone.
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, renderer: "fullscreen" }];
    renderPanel({ harness: "claude", conversation: { show, first: true } });
    expect((q("kb-term-conversation") as HTMLButtonElement).disabled).toBe(true);
    expect(q("kb-term-conversation")!.title).toBe("");
  });

  it("a program outside the table keeps the Conversation icon while a session is linked: its capture can be read", async () => {
    await mountWith({ harness: "codex", sid: "s1" });
    const conv = (): HTMLButtonElement => q("kb-term-bar-conversation") as HTMLButtonElement;
    expect(conv().disabled).toBe(false);
    renderPanel({ sid: "" });
    expect(conv().disabled).toBe(true);
  });

  it("the Conversation icon is off for a program with no conversation; an agent with no session yet keeps it and is told why", async () => {
    await mountWith({ harness: "shell", sid: "" });
    const conv = (): HTMLButtonElement => q("kb-term-bar-conversation") as HTMLButtonElement;
    expect(conv().disabled).toBe(true);
    expect(conv().title).toBe("Conversation: This program has no conversation");
    openMore();
    expect((q("kb-term-conversation") as HTMLButtonElement).disabled).toBe(true);
    expect(host!.querySelector(".kb-menu__reason")!.textContent).toBe("This program has no conversation");
    // Nobody has said what runs there: nothing is claimed about it.
    renderPanel({ harness: "terminal", sid: "" });
    expect(conv().disabled).toBe(false);
    renderPanel({ harness: "claude", sid: "" });
    expect(conv().disabled).toBe(false);
    const { toast } = await import("../lib/toast");
    vi.mocked(toast.info).mockClear();
    await act(async () => conv().click());
    const said = [text("kb-term-status"), ...vi.mocked(toast.info).mock.calls.map((c) => String(c[0]))];
    expect(said).toContain(CONV_HINT_TEXT);
  });

  describe("TERMUI: the terminal's text size", () => {
    // The size is a preference of the browser: a step here must not reach the tests after these.
    afterEach(() => {
      window.localStorage.removeItem(TERM_FONT_KEY);
      __resetTermFont();
    });

    it("the two icons: disabled until the stream is live, the size in the tooltip, and a step moves the readout at once", async () => {
      await mountWith();
      const down = (): HTMLButtonElement => q("kb-term-bar-fontDown") as HTMLButtonElement;
      const up = (): HTMLButtonElement => q("kb-term-bar-fontUp") as HTMLButtonElement;
      expect(down().getAttribute("aria-label")).toBe("Smaller text");
      expect(up().getAttribute("aria-label")).toBe("Larger text");
      expect(down().title).toBe("Smaller text, now 14 px");
      expect(up().title).toBe("Larger text, now 14 px");
      // Not live yet: nothing to resize.
      expect(down().disabled).toBe(true);
      expect(up().disabled).toBe(true);
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
      expect(down().disabled).toBe(false);
      expect(up().disabled).toBe(false);
      rig.reply(200, { cols: 155, rows: 40, owner: "kb-term" });
      act(() => up().click());
      expect(up().title).toBe("Larger text, now 15 px");
      expect(down().title).toBe("Smaller text, now 15 px");
      // The take that follows the click is let out before the test ends.
      await new Promise((r) => setTimeout(r, 320));
      await settle(10);
      expect(up().title).toBe("Larger text, now 15 px");
    });

    it("the menu has a row for each text size, and Default text size only while the size is not the default", async () => {
      await mountWith();
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
      openMore();
      expect(text("kb-term-more-font-down")).toBe("Smaller text");
      expect(text("kb-term-more-font-up")).toBe("Larger text");
      expect(q("kb-term-more-font-up")!.title).toBe("Larger text, now 14 px");
      expect(q("kb-term-more-font-reset")).toBeNull();
      const ids = items();
      expect(ids.indexOf("kb-term-more-font-down")).toBe(ids.indexOf("kb-term-more-fit") + 1);
      expect(ids.indexOf("kb-term-more-font-up")).toBe(ids.indexOf("kb-term-more-font-down") + 1);
      rig.reply(200, { cols: 180, rows: 46, owner: "kb-term" });
      act(() => q("kb-term-more-font-down")!.click());
      openMore();
      expect(q("kb-term-more-font-down")!.title).toBe("Smaller text, now 13 px");
      expect(text("kb-term-more-font-reset")).toBe("Default text size");
      expect(items().indexOf("kb-term-more-font-reset")).toBe(items().indexOf("kb-term-more-font-up") + 1);
      rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
      act(() => q("kb-term-more-font-reset")!.click());
      expect(q("kb-term-bar-fontUp")!.title).toBe("Larger text, now 14 px");
      openMore();
      expect(q("kb-term-more-font-reset")).toBeNull();
      await new Promise((r) => setTimeout(r, 320));
      await settle(10);
    });
  });

  it("TERMUI: Expand output is offered where its menu row is, disabled with the same reason, and sends Ctrl-O once", async () => {
    const expand = (): HTMLButtonElement | null => q("kb-term-bar-expand") as HTMLButtonElement | null;
    liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
    await mountWith({ harness: "claude" });
    act(() => lastSession!.callbacks.onState(LIVE_ST));
    expect(expand()!.disabled).toBe(false);
    expect(expand()!.title).toBe("Expand output: Sends Ctrl-O to the agent");
    expect(expand()!.closest(".kb-term__tgroup")!.getAttribute("data-group")).toBe("tools");
    sendInputMock.mockClear();
    act(() => expand()!.click());
    expect(sendInputMock.mock.calls).toEqual([["\u000f"]]);
    liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true }];
    renderPanel();
    expect(expand()!.disabled).toBe(true);
    expect(expand()!.title).toBe("Expand output: Waiting on your answer");
  });

  it("TERMUI: the End icon asks the host (which confirms), reads Remove for an ended terminal, waits while pending, and is absent without a host End", async () => {
    const end = vi.fn();
    await mountWith({ onRequestEnd: end });
    const btn = (): HTMLButtonElement => q("kb-term-bar-end") as HTMLButtonElement;
    expect(btn().getAttribute("aria-label")).toBe("End");
    expect(btn().className).toContain("kb-term__vbtn--danger");
    act(() => btn().click());
    expect(end).toHaveBeenCalledTimes(1);
    renderPanel({ onRequestEnd: end, endRemove: true });
    expect(btn().getAttribute("aria-label")).toBe("Remove");
    renderPanel({ onRequestEnd: end, endPending: true });
    expect(btn().disabled).toBe(true);
    renderPanel({ onRequestEnd: undefined });
    expect(q("kb-term-bar-end")).toBeNull();
  });

  it("TERMUI: the Icon guide lists every icon the bar can show, in bar order", async () => {
    await mountWith();
    pressRow("kb-term-more-guide");
    const names = Array.from(q("kb-term-icon-guide")!.querySelectorAll(".kb-term__guide-row")).map((r) => r.firstElementChild!.nextElementSibling!.firstChild!.textContent);
    expect(names).toEqual([
      "Conversation",
      "Fit to window",
      "Release grid",
      "Smaller text",
      "Larger text",
      "Commands",
      "Terminals",
      "Find",
      "Expand output",
      "Full screen",
      "Exit full screen",
      "Panels",
      "End",
      "More",
      "Close",
    ]);
    for (const r of Array.from(q("kb-term-icon-guide")!.querySelectorAll(".kb-term__guide-row"))) expect(r.querySelector("svg")).not.toBeNull();
  });

  describe("TERMUI: the Fit icon says when the grid does not match the window", () => {
    // The fixture: a 201x48 grid in a 1400x800 box fits at font 11 and leaves 73 px beside and 103 px
    // under it (a cell is 6.6 x 14.5 px): room unused. 166x43 is the grid Fit to window asks for there.
    const fitState = (): string | null => host!.querySelector("[data-kb-term]")!.getAttribute("data-kb-term-fit");
    const untilSettled = async (): Promise<void> => {
      for (let i = 0; i < 40 && fitState() !== "settled"; i += 1) {
        await new Promise((r) => setTimeout(r, 25));
        await settle(1);
      }
      expect(fitState()).toBe("settled");
    };
    const fitBtn = (): HTMLButtonElement => q("kb-term-fit") as HTMLButtonElement;
    const attn = (): string | null => fitBtn().getAttribute("data-attn");
    const live = (): void => act(() => lastSession!.callbacks.onState(LIVE_ST));

    it("room left unused: the icon is marked and named, in its tooltip, its description and the menu row's hint", async () => {
      await mountWith();
      live();
      await untilSettled();
      expect(host!.querySelector("[data-kb-term]")!.getAttribute("data-kb-term-slack")).toBe("73x103");
      expect(attn()).toBe("mismatch");
      expect(fitBtn().getAttribute("aria-label")).toBe("Fit to window");
      expect(fitBtn().title).toBe("Fit to window: the grid leaves room unused in this window");
      expect(fitBtn().getAttribute("aria-description")).toBe("The grid leaves room unused in this window");
      expect(fitBtn().disabled).toBe(false);
      openMore();
      const row = q("kb-term-more-fit")!;
      expect(row.getAttribute("data-attn")).toBe("mismatch");
      expect(row.title).toBe("The grid leaves room unused in this window");
      expect(row.textContent).toBe("Fit to window");
    });

    it("a cropped grid: the icon says the grid is larger than the window, and the Readouts line says cropped", async () => {
      box = { w: 800, h: 800 };
      await mountWith();
      live();
      await untilSettled();
      expect(q("kb-term-cropped")).not.toBeNull();
      expect(attn()).toBe("mismatch");
      expect(fitBtn().title).toBe("Fit to window: the grid is larger than this window");
      expect(fitBtn().getAttribute("aria-description")).toBe("The grid is larger than this window");
      openMore();
      expect(q("kb-term-more-fit")!.title).toBe("The grid is larger than this window");
      // The line ends with the word, after the font; who owns the grid is not this test's matter.
      const readouts = text("kb-term-more-readouts");
      expect(readouts.startsWith("click to type \u00b7 201x48 \u00b7 ")).toBe(true);
      expect(readouts.endsWith(" \u00b7 font 9px \u00b7 cropped")).toBe(true);
    });

    it("the Readouts line has no such word while the grid is whole", async () => {
      await mountWith();
      live();
      await untilSettled();
      openMore();
      const readouts = text("kb-term-more-readouts");
      expect(readouts.endsWith(" \u00b7 font 11px")).toBe(true);
      expect(readouts).not.toContain("cropped");
    });

    it("never while the stream is not live: connecting, reconnecting and ended show no mark", async () => {
      await mountWith();
      await untilSettled();
      // Fitted and settled, but the stream has not gone live yet.
      expect(attn()).toBeNull();
      expect(fitBtn().title).toBe("Fit to window");
      live();
      expect(attn()).toBe("mismatch");
      act(() => lastSession!.callbacks.onState({ ...LIVE_ST, phase: "reconnecting", caption: "reconnecting" }));
      expect(attn()).toBeNull();
      live();
      expect(attn()).toBe("mismatch");
      act(() => lastSession!.callbacks.onState({ ...LIVE_ST, phase: "ended", caption: "ended", exitCode: 0 }));
      expect(attn()).toBeNull();
      expect(fitBtn().hasAttribute("aria-description")).toBe(false);
      openMore();
      expect(q("kb-term-more-fit")!.hasAttribute("data-attn")).toBe(false);
      expect(q("kb-term-more-fit")!.hasAttribute("title")).toBe(false);
    });

    it("goes with the settled fit of a grid that matches, and is not shown again on the way there", async () => {
      await mountWith();
      live();
      await untilSettled();
      expect(attn()).toBe("mismatch");
      // The size owner sets the grid Fit to window asks for in this box.
      act(() => lastSession!.sink.resize(166, 43));
      // The old measure was of another grid: it marks nothing while the passes for the new one run.
      expect(fitState()).toBe("pending");
      expect(attn()).toBeNull();
      await untilSettled();
      expect(host!.querySelector("[data-kb-term]")!.getAttribute("data-kb-term-slack")).toBe("6x5");
      expect(attn()).toBeNull();
      expect(fitBtn().title).toBe("Fit to window");
      // Somebody else chooses a grid again: the mark waits for the settled measure of it.
      act(() => lastSession!.sink.resize(120, 40));
      expect(attn()).toBeNull();
      await untilSettled();
      expect(attn()).toBe("mismatch");
    });

    it("does not blink through the passes of a refit: a resized window keeps the mark until the next settled fit decides", async () => {
      await mountWith();
      live();
      await untilSettled();
      expect(attn()).toBe("mismatch");
      box = { w: 1420, h: 810 };
      act(() => roCallbacks.forEach((cb) => cb()));
      expect(fitState()).toBe("pending");
      expect(attn()).toBe("mismatch");
      await new Promise((r) => setTimeout(r, 110));
      await settle(1);
      expect(attn()).toBe("mismatch");
      await untilSettled();
      expect(attn()).toBe("mismatch");
      // The window shrinks onto the grid: one settled fit later the mark is gone.
      box = { w: 1330, h: 700 };
      act(() => roCallbacks.forEach((cb) => cb()));
      expect(attn()).toBe("mismatch");
      await new Promise((r) => setTimeout(r, 110));
      await settle(1);
      await untilSettled();
      expect(host!.querySelector("[data-kb-term]")!.getAttribute("data-kb-term-slack")).toBe("3x3");
      expect(attn()).toBeNull();
    });

    it("a Fit that works: no mark while the request is in flight, none while the stream follows with the new grid, none after", async () => {
      await mountWith();
      live();
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
      await untilSettled();
      expect(attn()).toBe("mismatch");
      rig.reply(200, { cols: 166, rows: 43, owner: "kb-term" });
      act(() => fitBtn().click());
      expect(fitBtn().disabled).toBe(true);
      expect(attn()).toBeNull();
      expect(fitBtn().title).toBe("Fit to window");
      await settle(10);
      // The answer is in, the stream's resize is not: the old grid's measure is not believed again.
      expect(fitBtn().disabled).toBe(false);
      expect(attn()).toBeNull();
      await new Promise((r) => setTimeout(r, 100));
      await settle(1);
      expect(attn()).toBeNull();
      act(() => lastSession!.sink.resize(166, 43));
      expect(attn()).toBeNull();
      await untilSettled();
      expect(attn()).toBeNull();
      await new Promise((r) => setTimeout(r, GRID_FOLLOW_MS + 50));
      await settle(1);
      expect(attn()).toBeNull();
    });

    it("a Fit that changed nothing: the mark is back once the grid had its time to follow and did not", async () => {
      await mountWith();
      live();
      act(() => lastSession!.callbacks.onViewer("ws-viewer00001"));
      await untilSettled();
      rig.reply(500, { title: "no" });
      act(() => fitBtn().click());
      await settle(10);
      expect(fitBtn().disabled).toBe(false);
      expect(attn()).toBeNull();
      await new Promise((r) => setTimeout(r, GRID_FOLLOW_MS + 50));
      await settle(1);
      expect(attn()).toBe("mismatch");
    });

    it("a terminal the list says has ended shows no mark, whatever its stream says", async () => {
      await mountWith();
      live();
      await untilSettled();
      expect(attn()).toBe("mismatch");
      rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, pane_dead: true }];
      renderPanel();
      expect(attn()).toBeNull();
    });
  });

  it("the state is a StateMark with its word: needs you on a blocked live terminal, idle on a quiet one, ended once it ended", async () => {
    liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true }];
    await mountWith();
    act(() => lastSession!.callbacks.onState(LIVE_ST));
    const mark = (): string => q("kb-term-state")!.querySelector('[role="img"]')!.getAttribute("aria-label")!;
    expect(mark()).toBe("needs you");
    expect(text("kb-term-state")).toBe("needs you");
    liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    renderPanel();
    expect(mark()).toBe("idle");
    expect(text("kb-term-state")).toBe("idle");
    act(() => lastSession!.callbacks.onState({ ...LIVE_ST, phase: "ended", caption: "ended", exitCode: 0 }));
    expect(mark()).toBe("ended");
    expect(text("kb-term-state")).toBe("ended");
    expect(bar().querySelector(".kb-term__dot")).toBeNull();
  });

  it("More is a Menu in the verb order with End last, after a rule", async () => {
    await mountWith({ onRequestEnd: () => {}, headerActions: <button data-testid="kb-term-commands-btn">Cmd</button> });
    expect(q("kb-term-more")!.getAttribute("aria-haspopup")).toBe("menu");
    expect(host!.querySelector(".kb-menu__surface")).toBeNull();
    openMore();
    expect(q("kb-term-more")!.getAttribute("aria-expanded")).toBe("true");
    expect(items()).toEqual([
      "kb-term-conversation",
      "kb-term-more-fit",
      "kb-term-more-font-down",
      "kb-term-more-font-up",
      "kb-term-more-commands",
      "kb-term-more-find",
      "kb-term-more-attach",
      "kb-term-more-expand",
      "kb-term-more-key-tool-activity",
      "kb-term-more-key-queued-message",
      "kb-term-more-fullscreen",
      "kb-term-colours",
      "kb-term-screen-reader",
      "kb-term-more-readouts",
      "kb-term-more-guide",
      "kb-term-end",
    ]);
    const surface = host!.querySelector(".kb-menu__surface")!;
    const kids = Array.from(surface.children);
    const endRow = q("kb-term-end")!.parentElement!;
    expect(kids[kids.length - 1]).toBe(endRow);
    expect(kids[kids.length - 2]!.getAttribute("role")).toBe("separator");
    expect(q("kb-term-end")!.className).toContain("kb-menu__item--danger");
  });

  it("ATTACH: Upload files opens the files, several at once, outside the menu that closes behind it; the terminal gets the keyboard when they are chosen", async () => {
    await mountWith();
    openMore();
    const input = q("kb-term-file") as HTMLInputElement;
    expect(input.multiple).toBe(true);
    expect(input.closest(".kb-menu__surface")).toBeNull();
    const opened = vi.spyOn(input, "click");
    act(() => q("kb-term-more-attach")!.click());
    expect(opened).toHaveBeenCalledTimes(1);
    expect(q("kb-term-file")).toBe(input);
    const term = terms[terms.length - 1];
    term.focus.mockClear();
    // Too big to go anywhere: this is about the door, not the upload.
    const big = Object.defineProperty(new File(["x"], "big.bin"), "size", { value: 33 * 1024 * 1024 });
    Object.defineProperty(input, "files", { value: [big], configurable: true });
    await act(async () => void input.dispatchEvent(new Event("change", { bubbles: true })));
    expect(term.focus).toHaveBeenCalled();
    const { toast } = await import("../lib/toast");
    expect(vi.mocked(toast.err).mock.calls.map((c) => c[0])).toContain("big.bin: Over the 32 MiB per-file limit.");
  });

  it("FSR2: the Conversation row of a full-screen Claude is disabled with its reason; a full-screen omp's and a classic terminal's are live", async () => {
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, renderer: "fullscreen" }];
    await mountWith({ harness: "claude" });
    openMore();
    const conv = q("kb-term-conversation") as HTMLButtonElement;
    expect(conv.disabled).toBe(true);
    // The reason is a visible caption on the row, named by aria-describedby.
    const reason = host!.querySelector(".kb-menu__reason")!;
    expect(reason.textContent).toBe("Not available: Claude was started with its own full-screen renderer");
    expect(conv.getAttribute("aria-describedby")).toBe(reason.id);
    expect(items()[0]).toBe("kb-term-conversation");
    renderPanel({ harness: "omp" });
    expect((q("kb-term-conversation") as HTMLButtonElement).disabled).toBe(false);
    rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null }];
    renderPanel();
    const classic = q("kb-term-conversation") as HTMLButtonElement;
    expect(classic.disabled).toBe(false);
    expect(classic.getAttribute("aria-describedby")).toBeNull();
  });

  describe("TERMEXPAND", () => {
    const expandRow = (): HTMLButtonElement | null => q("kb-term-more-expand") as HTMLButtonElement | null;
    const reasonOf = (): string | null => host!.querySelector(".kb-menu__reason")?.textContent ?? null;

    it("claude, live, not blocked: the row follows Find and Upload files, and one click sends exactly Ctrl-O once", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude", headerActions: <button data-testid="kb-term-commands-btn">Cmd</button> });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      const ids = items();
      expect(ids.slice(ids.indexOf("kb-term-more-find"), ids.indexOf("kb-term-more-expand") + 1)).toEqual(["kb-term-more-find", "kb-term-more-attach", "kb-term-more-expand"]);
      expect(expandRow()!.disabled).toBe(false);
      expect(expandRow()!.getAttribute("title")).toBe("Sends Ctrl-O to the agent");
      expect(text("kb-term-more-expand")).toContain("Expand output");
      sendInputMock.mockClear();
      act(() => expandRow()!.click());
      expect(sendInputMock.mock.calls).toEqual([["\u000f"]]);
    });

    it("a blocked session, and one with a pending request, disable the row with the reason and send nothing", async () => {
      for (const extra of [{ blocked: true }, { blocked: false, request: { kind: "question" } }]) {
        liveRows = [{ session_id: "s1", term: "abcd1234", ...extra }];
        await mountWith({ harness: "claude" });
        act(() => lastSession!.callbacks.onState(LIVE_ST));
        openMore();
        expect(expandRow()!.disabled).toBe(true);
        expect(reasonOf()).toBe("Waiting on your answer");
        sendInputMock.mockClear();
        act(() => expandRow()!.click());
        expect(sendInputMock).not.toHaveBeenCalled();
        act(() => root!.unmount());
        host!.remove();
        host = root = null;
      }
    });

    it("a blocked beat arriving after the render disables the row and nothing is sent", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      expect(expandRow()!.disabled).toBe(false);
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true }];
      renderPanel();
      expect(expandRow()!.disabled).toBe(true);
      sendInputMock.mockClear();
      act(() => expandRow()!.click());
      expect(sendInputMock).not.toHaveBeenCalled();
    });

    it("Enter and click on the disabled row after the flip send nothing", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      const btn = expandRow()!;
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true }];
      renderPanel();
      sendInputMock.mockClear();
      // Keyboard activation of the now-disabled row (and any stale handler) must not send.
      act(() => {
        expandRow()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
        expandRow()!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
        btn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      expect(sendInputMock).not.toHaveBeenCalled();
    });

    it("a terminal that is not live says Not attached and sends nothing", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      act(() => lastSession!.callbacks.onState({ ...LIVE_ST, phase: "reconnecting" }));
      openMore();
      expect(expandRow()!.disabled).toBe(true);
      expect(reasonOf()).toBe("Not attached");
      sendInputMock.mockClear();
      act(() => expandRow()!.click());
      expect(sendInputMock).not.toHaveBeenCalled();
    });

    // The activation reads the live row from the query cache and the phase from a ref the session callback
    // updates, not the last render: both changes below are made inside one act with the click, so no render
    // runs between them and the click (the row is still enabled in the DOM).
    const rerenderWith = (qc: QueryClient): void =>
      act(() =>
        root!.render(
          <QueryClientProvider client={qc}>
            <TerminalPanel termId="abcd1234" sid="s1" harness="claude" />
          </QueryClientProvider>,
        ),
      );

    it("a blocked beat that reached the cache but not yet a render sends nothing", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      const qc = new QueryClient();
      qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", term: "abcd1234", blocked: false }]);
      rerenderWith(qc);
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      expect(expandRow()!.disabled).toBe(false);
      sendInputMock.mockClear();
      act(() => {
        qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", term: "abcd1234", blocked: true }]);
        expandRow()!.click();
      });
      expect(sendInputMock).not.toHaveBeenCalled();
    });

    it("a pending request in the cache blocks the send too, and an unblocked cache row still sends", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      const qc = new QueryClient();
      rerenderWith(qc);
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      sendInputMock.mockClear();
      act(() => {
        qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", term: "abcd1234", blocked: false, request: { kind: "question" } }]);
        expandRow()!.click();
      });
      expect(sendInputMock).not.toHaveBeenCalled();
      openMore();
      act(() => {
        qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", term: "abcd1234", blocked: false }]);
        expandRow()!.click();
      });
      expect(sendInputMock.mock.calls).toEqual([["\u000f"]]);
    });

    it("a session that left the attached phase before any render sends nothing", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
      await mountWith({ harness: "claude" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      expect(expandRow()!.disabled).toBe(false);
      sendInputMock.mockClear();
      act(() => {
        lastSession!.callbacks.onState({ ...LIVE_ST, phase: "reconnecting" });
        expandRow()!.click();
      });
      expect(sendInputMock).not.toHaveBeenCalled();
    });

    it("omp has the row, also while it asks for an approval, but not in a question; a harness that is neither has none", async () => {
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true, request: { kind: "permission" } }];
      await mountWith({ harness: "omp" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      expect(expandRow()!.disabled).toBe(false);
      sendInputMock.mockClear();
      act(() => expandRow()!.click());
      expect(sendInputMock.mock.calls).toEqual([["\u000f"]]);
      liveRows = [{ session_id: "s1", term: "abcd1234", blocked: true, request: { kind: "question" } }];
      renderPanel();
      openMore();
      expect(expandRow()!.disabled).toBe(true);
      expect(reasonOf()).toBe("Waiting on your answer");
      renderPanel({ harness: "codex" });
      openMore();
      expect(expandRow()).toBeNull();
    });
  });

  describe("the rows of the agent's own keys", () => {
    const TOOLS = "kb-term-more-key-tool-activity";
    const QUEUED = "kb-term-more-key-queued-message";
    const btn = (id: string): HTMLButtonElement | null => q(id) as HTMLButtonElement | null;

    it("omp: each sends its key once, through the terminal's own input", async () => {
      await mountWith({ harness: "omp" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      sendInputMock.mockClear();
      openMore();
      expect(text(TOOLS)).toBe("Show or hide tool activity");
      act(() => btn(TOOLS)!.click());
      openMore();
      expect(text(QUEUED)).toBe("Edit the queued message");
      act(() => btn(QUEUED)!.click());
      expect(sendInputMock.mock.calls).toEqual([["\u001b[111;6u"], ["\u001b[1;2A"]]);
    });

    it("off with the reason while the terminal is not live, also when that came after the last render", async () => {
      await mountWith({ harness: "omp" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      openMore();
      sendInputMock.mockClear();
      act(() => {
        lastSession!.callbacks.onState({ ...LIVE_ST, phase: "reconnecting" });
        btn(TOOLS)!.click();
      });
      expect(sendInputMock).not.toHaveBeenCalled();
      openMore();
      for (const id of [TOOLS, QUEUED]) {
        expect(btn(id)!.disabled, id).toBe(true);
        // The reason stands beside the row, and names it for a screen reader.
        const why = btn(id)!.getAttribute("aria-describedby");
        expect(why && document.getElementById(why)?.textContent, id).toBe("Not attached");
      }
    });

    it("not to a program that lies over omp, and that is said; a full-screen omp gets it", async () => {
      const { toast } = await import("../lib/toast");
      vi.mocked(toast.info).mockClear();
      const term = await mountWith({ harness: "omp" });
      act(() => lastSession!.callbacks.onState(LIVE_ST));
      const { buffer } = term as unknown as { buffer: { active: object; normal: object } };
      Object.defineProperty(term, "buffer", { value: { ...buffer, active: { ...buffer.active, type: "alternate" } } });
      sendInputMock.mockClear();
      openMore();
      act(() => btn(TOOLS)!.click());
      expect(sendInputMock).not.toHaveBeenCalled();
      expect(vi.mocked(toast.info).mock.calls).toEqual([["Not sent: another program is on the screen."]]);
      rows = [{ id: "abcd1234", state: "working", cols: 201, rows: 48, grid_owner: null, renderer: "fullscreen" }];
      renderPanel();
      openMore();
      act(() => btn(TOOLS)!.click());
      expect(sendInputMock.mock.calls).toEqual([["\u001b[111;6u"]]);
    });

    it("claude and a shell have none", async () => {
      await mountWith({ harness: "claude" });
      openMore();
      expect(btn(TOOLS)).toBeNull();
      renderPanel({ harness: "shell" });
      openMore();
      expect(btn(QUEUED)).toBeNull();
    });
  });

  it("the End row: Remove for a stale or ended terminal, disabled while pending, and ONE request per press", async () => {
    const end = vi.fn();
    await mountWith({ onRequestEnd: end });
    openMore();
    expect(text("kb-term-end")).toBe("End");
    act(() => q("kb-term-end")!.click());
    expect(end).toHaveBeenCalledTimes(1);
    renderPanel({ endRemove: true });
    openMore();
    expect(text("kb-term-end")).toBe("Remove");
    act(() => q("kb-term-end")!.click());
    expect(end).toHaveBeenCalledTimes(2);
    renderPanel({ endRemove: false, endPending: true });
    openMore();
    expect((q("kb-term-end") as HTMLButtonElement).disabled).toBe(true);
  });

  it("without a host End (no onRequestEnd) there is no End row at all", async () => {
    await mountWith();
    openMore();
    expect(q("kb-term-end")).toBeNull();
  });

  it("the Commands row is absent when the host passes no Commands button", async () => {
    await mountWith();
    openMore();
    expect(q("kb-term-more-commands")).toBeNull();
  });

  it("Release appears in the menu only while the web owns the grid; Fit is the bar's Fit too", async () => {
    await mountWith();
    openMore();
    expect(q("kb-term-more-release")).toBeNull();
    expect(q("kb-term-more-fit")!.textContent).toBe("Fit to window");
  });

  it("TERMUI: the Find box is the input, the match note, Previous, Next and Close find, in that order in the tree (so on screen and for Tab)", async () => {
    const term = await mountWith();
    term.buf.lines = [{ text: "alpha one", wrapped: false }, { text: "alpha two", wrapped: false }];
    act(() => q("kb-term-find-toggle")!.click());
    const box = host!.querySelector(".kb-term__find")!;
    // The input sits in its field (the box the bar sizes); every other part is the box's own child.
    const order = Array.from(box.children)
      .filter((el) => el.tagName !== "svg")
      .map((el) => (el.classList.contains("kb-term__findfield") ? el.firstElementChild! : el).getAttribute("data-testid"));
    expect(order).toEqual(["kb-term-find-input", "kb-term-find-note", "kb-term-find-prev", "kb-term-find-next", "kb-term-find-close"]);
    // The only thing before the input is the magnifier, which is not a control.
    expect(box.firstElementChild!.tagName).toBe("svg");
    expect(box.firstElementChild!.getAttribute("aria-hidden")).toBe("true");
    expect(Array.from(box.querySelectorAll("input, button")).map((el) => el.getAttribute("data-testid"))).toEqual([
      "kb-term-find-input",
      "kb-term-find-prev",
      "kb-term-find-next",
      "kb-term-find-close",
    ]);
    // The note is one element in two parts: its number, and its words (which a tight bar clips).
    const input = q("kb-term-find-input") as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      setter.call(input, "alpha");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
    const note = q("kb-term-find-note")!;
    expect(note.textContent).toBe("2 matches");
    expect(note.title).toBe("2 matches");
    expect(note.querySelector(".kb-term__findnote-lead")!.textContent).toBe("2");
  });

  it("Find lives in the title bar: Enter is next, Shift-Enter previous, Esc closes and hands focus back", async () => {
    const term = await mountWith();
    term.buf.lines = [{ text: "alpha one", wrapped: false }, { text: "alpha two", wrapped: false }];
    expect(host!.querySelector(".kb-term__findbar")).toBeNull();
    act(() => q("kb-term-find-toggle")!.click());
    const input = q("kb-term-find-input") as HTMLInputElement;
    expect(bar().contains(input)).toBe(true);
    expect(bar().contains(q("kb-term-find-note"))).toBe(true);
    expect(input.getAttribute("aria-label")).toBe("Find in terminal");
    for (const [id, name] of [
      ["kb-term-find-prev", "Previous match"],
      ["kb-term-find-next", "Next match"],
      ["kb-term-find-close", "Close find"],
    ] as const) {
      expect(bar().contains(q(id)), id).toBe(true);
      expect(q(id)!.getAttribute("aria-label")).toBe(name);
    }
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      setter.call(input, "alpha");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const key = (k: string, shiftKey = false): void =>
      act(() => void input.dispatchEvent(new KeyboardEvent("keydown", { key: k, shiftKey, bubbles: true })));
    key("Enter");
    expect(term.select).toHaveBeenLastCalledWith(0, 0, 5);
    key("Enter");
    expect(term.select).toHaveBeenLastCalledWith(0, 1, 5);
    key("Enter", true);
    expect(term.select).toHaveBeenLastCalledWith(0, 0, 5);
    act(() => q("kb-term-find-next")!.click());
    expect(term.select).toHaveBeenLastCalledWith(0, 1, 5);
    act(() => q("kb-term-find-prev")!.click());
    expect(term.select).toHaveBeenLastCalledWith(0, 0, 5);
    key("Escape");
    expect(q("kb-term-find-input")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-find-toggle"));
  });

  it("the Find and Full screen rows of the menu do what the bar's buttons do", async () => {
    await mountWith();
    pressRow("kb-term-more-find");
    expect(bar().contains(q("kb-term-find-input"))).toBe(true);
    expect(q("kb-term-find-toggle")!.getAttribute("aria-pressed")).toBe("true");
    act(() => q("kb-term-find-close")!.click());
    openMore();
    await act(async () => {
      q("kb-term-more-fullscreen")!.click();
    });
    await settle(2);
    expect(q("kb-terminal")!.hasAttribute("data-kb-cover")).toBe(true);
  });

  it("the Icon guide row opens a dialog that Esc and its close button dismiss, and both give the focus back to More", async () => {
    await mountWith();
    pressRow("kb-term-more-guide");
    const g = q("kb-term-icon-guide")!;
    expect(g.getAttribute("role")).toBe("dialog");
    expect(g.textContent).toContain("Full screen");
    act(() => void g.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(q("kb-term-icon-guide")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-more"));
    pressRow("kb-term-more-guide");
    q("kb-term-icon-guide-close")!.focus();
    act(() => q("kb-term-icon-guide-close")!.click());
    expect(q("kb-term-icon-guide")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-more"));
  });

  it("the Icon guide closes when the focus leaves it for another control, and does not take the focus back", async () => {
    await mountWith();
    pressRow("kb-term-more-guide");
    const leave = (to: Element | null): void =>
      act(() => void q("kb-term-icon-guide-close")!.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: to })));
    // Focus that goes nowhere (the window lost it) or stays inside leaves the guide open.
    leave(null);
    leave(q("kb-term-icon-guide"));
    expect(q("kb-term-icon-guide")).not.toBeNull();
    q("kb-term-close")!.focus();
    leave(q("kb-term-close"));
    expect(q("kb-term-icon-guide")).toBeNull();
    expect(document.activeElement).toBe(q("kb-term-close"));
  });

  it("the Icon guide says how to leave the terminal by keyboard", async () => {
    await mountWith();
    pressRow("kb-term-more-guide");
    expect(text("kb-term-icon-guide-keys")).toBe(LEAVE_HINT);
    expect(LEAVE_HINT).toContain("F6");
  });

  describe("the keyboard's way out of the terminal", () => {
    beforeEach(() => {
      helperInput.on = true;
    });
    afterEach(() => {
      helperInput.on = false;
    });
    const input = (): HTMLElement => host!.querySelector<HTMLElement>(".xterm-helper-textarea")!;

    it("the terminal's input says the key that leaves it", async () => {
      await mountWith();
      expect(input().getAttribute("aria-description")).toBe(LEAVE_HINT);
    });

    it("F6 moves the focus to the first control of the title bar and is never the program's; F6 there comes back", async () => {
      const term = await mountWith();
      input().focus();
      sendInputMock.mockClear();
      const down = keyEv({ key: "F6" });
      expect(term.keyHandler!(down)).toBe(false);
      expect(down.preventDefault).toHaveBeenCalled();
      const first = bar().querySelector<HTMLElement>('button:not(:disabled):not([tabindex="-1"])');
      expect(first).not.toBeNull();
      expect(document.activeElement).toBe(first);
      // xterm asks for the keypress and the keyup of the same key too: both are swallowed, neither moves anything.
      q("kb-term-close")!.focus();
      expect(term.keyHandler!(keyEv({ key: "F6", type: "keypress" }))).toBe(false);
      expect(term.keyHandler!(keyEv({ key: "F6", type: "keyup" }))).toBe(false);
      expect(document.activeElement).toBe(q("kb-term-close"));
      expect(sendInputMock).not.toHaveBeenCalled();
      const back = new KeyboardEvent("keydown", { key: "F6", bubbles: true, cancelable: true });
      act(() => void q("kb-term-close")!.dispatchEvent(back));
      expect(back.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(input());
    });

    it("with the title bar away (the Conversation view is full screen), F6 goes to the view's own bar, and F6 there comes back", async () => {
      const term = await mountWith();
      // The view's bar as the reader mounts it, inside the pane.
      const viewBar = document.createElement("div");
      viewBar.className = "kb-convview__bar";
      const close = document.createElement("button");
      viewBar.appendChild(close);
      host!.querySelector(".kb-term__pane")!.prepend(viewBar);
      // What a title bar that is not drawn does in a browser: none of its controls takes the focus.
      for (const b of Array.from(bar().querySelectorAll<HTMLElement>("button"))) b.focus = () => {};
      input().focus();
      expect(term.keyHandler!(keyEv({ key: "F6" }))).toBe(false);
      expect(document.activeElement).toBe(close);
      const back = new KeyboardEvent("keydown", { key: "F6", bubbles: true, cancelable: true });
      act(() => void close.dispatchEvent(back));
      expect(back.defaultPrevented).toBe(true);
      expect(document.activeElement).toBe(input());
      // The F6 xterm has already answered bubbles up from its input: it is not an order to come back.
      close.focus();
      act(() => void input().dispatchEvent(new KeyboardEvent("keydown", { key: "F6", bubbles: true, cancelable: true })));
      expect(document.activeElement).toBe(close);
    });

    it("a chord with F6, and Tab, Shift+Tab and Esc, stay the program's", async () => {
      const term = await mountWith();
      input().focus();
      for (const ev of [{ key: "F6", shiftKey: true }, { key: "F6", ctrlKey: true }, { key: "Tab" }, { key: "Tab", shiftKey: true }, { key: "Escape" }]) {
        expect(term.keyHandler!(keyEv(ev)), JSON.stringify(ev)).toBe(true);
        expect(document.activeElement).toBe(input());
      }
    });

    it("Full screen entered from its icon keeps the focus on the icon; entered with the keyboard elsewhere, the terminal takes it", async () => {
      const term = await mountWith();
      q("kb-term-fullscreen")!.focus();
      term.focus.mockClear();
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(q("kb-terminal")!.hasAttribute("data-kb-cover")).toBe(true);
      expect(document.activeElement).toBe(q("kb-term-fullscreen"));
      expect(term.focus).not.toHaveBeenCalled();
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(q("kb-terminal")!.hasAttribute("data-kb-cover")).toBe(false);
      (document.activeElement as HTMLElement).blur();
      await act(async () => q("kb-term-fullscreen")!.click());
      await settle(2);
      expect(term.focus).toHaveBeenCalled();
    });
  });
});

describe("TERMLINKS dispatch and session ids are followable", () => {
  type Act = (e: Partial<MouseEvent>, t: string) => void;
  type Link = { text: string; range: { start: { x: number; y: number }; end: { x: number; y: number } }; activate: Act; hover(): void; leave(): void };
  const VERIFIED = "11111111-2222-4333-8444-555555555555";
  const OTHER = "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b";
  const click = { ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, detail: 1, clientX: 10, clientY: 10 };
  let openSpy: ReturnType<typeof vi.spyOn> | null = null;
  const wait = (): Promise<void> => new Promise((r) => setTimeout(r, LINK_DEFER_MS + 40));
  const down = (el: HTMLElement, x = 10, y = 10): void => {
    (el.querySelector(".xterm-screen") ?? el).dispatchEvent(new MouseEvent("mousedown", { clientX: x, clientY: y, button: 0, bubbles: true }));
  };

  async function setup(line: string, o: { dispatch?: boolean; live?: boolean } = {}) {
    dispatchFlag.v = o.dispatch ?? false;
    liveRows = o.live === false ? [] : [{ term: "abcd1234", session_id: VERIFIED }];
    openSpy = vi.spyOn(window, "open").mockImplementation(() => null);
    await mountPanel();
    const term = await profile();
    term.buf.lines = [{ text: line, wrapped: false }];
    const got: Array<Link[] | undefined> = [];
    term.linkProvider!.provideLinks(1, (l) => got.push(l as unknown as Link[]));
    return { term, el: (term as unknown as { element: HTMLElement }).element, links: got[0] ?? [], open: openSpy };
  }
  afterEach(() => {
    mouseMode.v = "none";
    dispatchFlag.v = false;
    openSpy?.mockRestore();
    openSpy = null;
  });

  it("a plain click on a session UUID opens its page in a NEW tab after the deferral", async () => {
    const { el, links, open } = await setup(`see ${OTHER} ok`);
    expect(links.map((l) => l.text)).toEqual([OTHER]);
    down(el);
    links[0].activate(click, OTHER);
    expect(open).not.toHaveBeenCalled();
    await wait();
    expect(open).toHaveBeenCalledWith(`/sessions/${OTHER}`, "_blank", "noopener,noreferrer");
  });

  it("a second press inside the window cancels it", async () => {
    const { el, links, open } = await setup(`see ${OTHER} ok`);
    down(el);
    links[0].activate(click, OTHER);
    down(el);
    links[0].activate({ ...click, detail: 2 }, OTHER);
    await wait();
    expect(open).not.toHaveBeenCalled();
  });

  it("a selection, a drag, a double-click, Shift and mouse tracking do not open; Ctrl and Cmd open at once", async () => {
    const { term, el, links, open } = await setup(`see ${OTHER} ok`);
    term.selection = "picked";
    down(el);
    links[0].activate(click, OTHER);
    term.selection = "";
    down(el);
    links[0].activate({ ...click, clientX: 30 }, OTHER);
    down(el);
    links[0].activate({ ...click, detail: 2 }, OTHER);
    links[0].activate({ ...click, shiftKey: true }, OTHER);
    mouseMode.v = "any";
    down(el);
    links[0].activate(click, OTHER);
    await wait();
    expect(open).not.toHaveBeenCalled();
    links[0].activate({ ...click, ctrlKey: true }, OTHER);
    expect(open).toHaveBeenCalledTimes(1);
    links[0].activate({ ...click, metaKey: true }, OTHER);
    expect(open).toHaveBeenCalledTimes(2);
    expect(open).toHaveBeenLastCalledWith(`/sessions/${OTHER}`, "_blank", "noopener,noreferrer");
  });

  it("d-N links to the board of the VERIFIED session only with dispatch on", async () => {
    const on = await setup("act d-12 done", { dispatch: true });
    expect(on.links.map((l) => l.text)).toEqual(["d-12"]);
    on.links[0].activate({ ...click, ctrlKey: true }, "d-12");
    const [go, target, features] = on.open.mock.calls[0] as string[];
    expect(go).toMatch(/^\/dispatch/);
    expect(go).toContain(VERIFIED);
    expect([target, features]).toEqual(["_blank", "noopener,noreferrer"]);
  });

  it("d-N is not a link with dispatch off", async () => {
    expect((await setup("act d-12 done", { dispatch: false })).links).toEqual([]);
  });

  it("d-N is not a link without a verified live row (the presumed props.sid does not count)", async () => {
    expect((await setup("act d-12 done", { dispatch: true, live: false })).links).toEqual([]);
  });

  it("the terminal's own session id is not linked", async () => {
    expect((await setup(`me ${VERIFIED}`)).links).toEqual([]);
  });

  it("a URL beats a token inside it; lookalikes are not links", async () => {
    const { links } = await setup(`https://a.dev/s/${OTHER} d-12a abc1234`, { dispatch: true });
    expect(links.map((l) => l.text)).toEqual([`https://a.dev/s/${OTHER}`]);
  });

  it("hover on a d-N link names the board, leave clears it", async () => {
    const { term, links } = await setup("act d-12 done", { dispatch: true });
    const el = (term as unknown as { element: HTMLElement }).element;
    expect(links.map((l) => l.text)).toEqual(["d-12"]);
    expect(el.title).toBe("");
    links[0].hover();
    expect(el.title).toBe(DISPATCH_HINT);
    expect(el.title).not.toBe("");
    links[0].leave();
    expect(el.title).toBe("");
  });

  it("hover names the new tab, leave clears it", async () => {
    const { term, links } = await setup(`see ${OTHER}`);
    const el = (term as unknown as { element: HTMLElement }).element;
    links[0].hover();
    expect(el.title).toBe("Open this session in a new tab");
    links[0].leave();
    expect(el.title).toBe("");
  });
});

describe("a mouse press leaves the keyboard in the terminal", () => {
  afterEach(() => {
    helperInput.on = false;
  });
  async function typing(): Promise<{ term: FakeTermInst; input: HTMLTextAreaElement }> {
    helperInput.on = true;
    await mountPanel();
    const term = await profile();
    const input = host!.querySelector<HTMLTextAreaElement>(".xterm-helper-textarea")!;
    act(() => input.focus());
    return { term, input };
  }
  const mouse = (el: Element, type: string): boolean => {
    let through = true;
    act(() => {
      through = el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, detail: 1 }));
    });
    return through;
  };
  // More by mouse: mousedown, the browser focuses the button, the click, then a click on the row.
  const chooseByMouse = (row: string): void => {
    const trigger = q("kb-term-more")!;
    mouse(trigger, "mousedown");
    act(() => trigger.focus());
    act(() => trigger.click());
    mouse(q(row)!, "click");
  };

  it("on every verb of the title bar; More and Close are left as they were", async () => {
    const { input } = await typing();
    const verbs = Array.from(host!.querySelectorAll<HTMLButtonElement>(".kb-term__bar button[data-bar-verb]")).filter(
      (b) => !b.disabled && !["more", "commands", "terminals", "close"].includes(b.dataset.barVerb!),
    );
    expect(verbs.map((b) => b.dataset.barVerb)).toEqual(expect.arrayContaining(["find", "fullscreen"]));
    for (const b of verbs) expect(mouse(b, "mousedown"), b.dataset.barVerb).toBe(false);
    expect(document.activeElement).toBe(input);
    expect(mouse(q("kb-term-more")!, "mousedown")).toBe(true);
    expect(mouse(q("kb-term-close")!, "mousedown")).toBe(true);
  });

  it("More by mouse: the terminal has the keyboard after the row; by keyboard: More has it", async () => {
    const { input } = await typing();
    chooseByMouse("kb-term-screen-reader");
    await settle(2);
    expect(document.activeElement).toBe(input);
    act(() => q("kb-term-more")!.focus());
    pressRow("kb-term-screen-reader");
    await settle(2);
    expect(document.activeElement).toBe(q("kb-term-more"));
  });

  it("Find opened by the mouse gives the keyboard back to the terminal when it closes", async () => {
    const { term } = await typing();
    // The guarded press: the focus has not moved when the click comes.
    act(() => q("kb-term-find-toggle")!.click());
    term.focus.mockClear();
    act(() => q("kb-term-find-close")!.click());
    expect(term.focus).toHaveBeenCalled();
    expect(document.activeElement).not.toBe(q("kb-term-find-toggle"));
  });

  it("Find opened from More by mouse does the same", async () => {
    const { term } = await typing();
    chooseByMouse("kb-term-more-find");
    term.focus.mockClear();
    act(() => q("kb-term-find-close")!.click());
    expect(term.focus).toHaveBeenCalled();
  });

  it("Find chosen again from More while it is open still gives the keyboard back to the terminal", async () => {
    const { term } = await typing();
    act(() => q("kb-term-find-toggle")!.click());
    act(() => q("kb-term-find-input")!.focus());
    chooseByMouse("kb-term-more-find");
    term.focus.mockClear();
    act(() => q("kb-term-find-close")!.click());
    expect(term.focus).toHaveBeenCalled();
  });

  it("Find closed by the mouse from the terminal leaves the keyboard there, also when a key had opened it", async () => {
    const { input } = await typing();
    act(() => q("kb-term-find-toggle")!.focus());
    act(() => q("kb-term-find-toggle")!.click());
    act(() => input.focus());
    act(() => q("kb-term-find-toggle")!.click());
    expect(q("kb-term-find-input")).toBeNull();
    expect(document.activeElement).toBe(input);
  });

  it("Find opened with the keyboard on its icon goes back to the icon", async () => {
    const { term } = await typing();
    act(() => q("kb-term-find-toggle")!.focus());
    act(() => q("kb-term-find-toggle")!.click());
    term.focus.mockClear();
    act(() => q("kb-term-find-close")!.click());
    expect(document.activeElement).toBe(q("kb-term-find-toggle"));
    expect(term.focus).not.toHaveBeenCalled();
  });
});
