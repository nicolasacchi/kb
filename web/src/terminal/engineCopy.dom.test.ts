// @vitest-environment jsdom
// The clipboard keys, a selection under a program's mouse, and a copy the browser refused: the engine is the real
// one, over a fake xterm that takes a mouse report for typing, as the real one does.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

interface FakeTerm {
  element: HTMLElement;
  selection: string;
  startCol: number;
  buf: { type: string; viewportY: number; baseY: number; length: number };
  /** Mouse moves that reached xterm. */
  moves: number;
  keyHandler: (ev: KeyboardEvent) => boolean;
  /** `CSI ? modes final` from the program. */
  modes(final: "h" | "l", ...modes: number[]): void;
  osc52(data: string): void;
}
const seam = vi.hoisted(() => ({
  terms: [] as unknown[],
  onProfile: null as null | ((p: unknown) => void),
  sent: [] as unknown[],
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 100;
    rows = 30;
    options: Record<string, unknown>;
    element: HTMLElement | undefined;
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    selection = "";
    startCol = 0;
    moves = 0;
    buf = { type: "normal", viewportY: 0, baseY: 0, length: 30 };
    keyHandler: (ev: KeyboardEvent) => boolean = () => true;
    private csi: Array<{ prefix?: string; final: string; run: (p: number[]) => boolean }> = [];
    private osc = new Map<number, (d: string) => boolean>();
    parser = {
      registerCsiHandler: (id: { prefix?: string; final: string }, run: (p: number[]) => boolean) => {
        this.csi.push({ ...id, run });
        return { dispose() {} };
      },
      registerOscHandler: (code: number, run: (d: string) => boolean) => {
        this.osc.set(code, run);
        return { dispose() {} };
      },
      registerEscHandler: () => ({ dispose() {} }),
    };
    constructor(o: Record<string, unknown>) {
      this.options = { ...o };
      seam.terms.push(this);
    }
    get buffer() {
      return { active: this.buf, normal: this.buf };
    }
    modes(final: string, ...modes: number[]): void {
      for (const h of this.csi) if (h.prefix === "?" && h.final === final) h.run(modes);
    }
    osc52(data: string): void {
      this.osc.get(52)?.(data);
    }
    open(host: HTMLElement): void {
      const el = document.createElement("div");
      el.tabIndex = -1;
      const screen = document.createElement("div");
      screen.className = "xterm-screen";
      el.appendChild(screen);
      el.addEventListener("mousemove", (e) => {
        this.moves += 1;
        // A report of a move without a button: user input, so the selection goes.
        if (e.buttons === 0) this.selection = "";
      });
      host.appendChild(el);
      this.element = el;
    }
    attachCustomKeyEventHandler(h: (ev: KeyboardEvent) => boolean): void {
      this.keyHandler = h;
    }
    hasSelection(): boolean {
      return this.selection !== "";
    }
    getSelection(): string {
      return this.selection;
    }
    getSelectionPosition() {
      return this.selection === "" ? undefined : { start: { x: this.startCol, y: 0 }, end: { x: 1, y: 1 } };
    }
    clearSelection(): void {
      this.selection = "";
    }
    loadAddon(): void {}
    registerLinkProvider(): void {}
    onData(): void {}
    onBinary(): void {}
    onScroll(): void {}
    onWriteParsed(): void {}
    onBell(): void {}
    onTitleChange(): void {}
    write(): void {}
    focus(): void {
      this.element?.focus();
    }
    blur(): void {}
    dispose(): void {
      this.element?.remove();
    }
  },
}));
vi.mock("@xterm/addon-image", () => ({ ImageAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss(): void {} } }));
vi.mock("@xterm/addon-unicode-graphemes", () => ({ UnicodeGraphemesAddon: class {} }));
vi.mock("./replyGuards", () => ({ installReplyGuards: () => {} }));
vi.mock("./pins", () => ({ profileMatchesBundle: () => true }));
vi.mock("./phone/PhoneTerminal", () => ({
  attachTerm: (term: { element?: HTMLElement; open(h: HTMLElement): void }, host: HTMLElement) => {
    if (!term.element) term.open(host);
    else if (term.element.parentElement !== host) host.appendChild(term.element);
  },
}));
vi.mock("./gfx", () => ({ attachGfx: () => ({ dispose() {}, setTheme() {} }) }));
vi.mock("./fonts", async (orig) => ({
  ...(await orig<typeof import("./fonts")>()),
  fontGate: () => ({ ready: Promise.resolve(true), done: Promise.resolve() }),
}));
vi.mock("./theme", () => ({ readTheme: () => ({ background: "#111111" }) }));
vi.mock("./ticketStash", () => ({ mintAhead: () => async () => ({ ticket: "t" }) }));
vi.mock("./session", async () => {
  const { FakeTermSession } = await import("./session.testkit");
  return {
    TermSession: class extends FakeTermSession {
      constructor(opts: { callbacks: { onProfile(p: unknown): void } }) {
        super();
        seam.onProfile = opts.callbacks.onProfile;
      }
      sendInput(d: string | Uint8Array): boolean {
        seam.sent.push(d);
        return true;
      }
    },
  };
});

import { __resetToasts, peekToasts } from "../lib/toast";
import { TermEngine, type EngineView } from "./engine";

const PROFILE = {
  t: "profile", xterm: "", serialize: "", width: "", image: "", cols: 100, rows: 30, scrollback: 50_000,
  scroll_on_erase_in_display: true, cell_px_w: 8, cell_px_h: 17, theme: null,
};

let host: HTMLElement;
let engine: TermEngine;
let view: EngineView;
let term: FakeTerm;
let allowed = true;
const writeText = vi.fn();

const settle = async (): Promise<void> => {
  for (let i = 0; i < 10; i += 1) await Promise.resolve();
};

beforeEach(() => {
  vi.useFakeTimers();
  __resetToasts();
  seam.terms.length = 0;
  seam.sent.length = 0;
  allowed = true;
  writeText.mockImplementation(async () => {
    if (!allowed) throw new Error("denied");
  });
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  host = document.createElement("div");
  document.body.appendChild(host);
  view = {
    host: () => host,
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
  };
  engine = new TermEngine("aaaa", "desktop");
  engine.attach(view);
  seam.onProfile!(PROFILE);
  term = seam.terms[0] as FakeTerm;
});
afterEach(() => {
  engine.dispose();
  host.remove();
  __resetToasts();
  delete (navigator as unknown as Record<string, unknown>).clipboard;
  vi.useRealTimers();
});

/** The program goes full screen and asks for every mouse move. */
function fullScreenAgent(): void {
  term.buf.type = "alternate";
  term.modes("h", 1049, 1003, 1006);
}
const move = (buttons: number): void => {
  term.element.firstElementChild!.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, cancelable: true, buttons }));
};
function press(key: string, mods: KeyboardEventInit = { ctrlKey: true }): { toXterm: boolean; prevented: boolean } {
  const ev = new KeyboardEvent("keydown", { key, cancelable: true, ...mods });
  const toXterm = term.keyHandler(ev);
  return { toXterm, prevented: ev.defaultPrevented };
}

describe("a selection while the program has the mouse", () => {
  it("survives the mouse moves until it is copied; then they reach the program again", async () => {
    fullScreenAgent();
    term.selection = "picked";
    move(0);
    move(0);
    expect(term.selection).toBe("picked");
    expect(term.moves).toBe(0);
    expect(press("c")).toEqual({ toXterm: false, prevented: true });
    expect(writeText).toHaveBeenCalledWith("picked");
    await settle();
    expect(term.selection).toBe("");
    move(0);
    expect(term.moves).toBe(1);
  });

  it("holds back nothing else: a drag, a move with no selection, a program without the mouse", () => {
    fullScreenAgent();
    move(0);
    expect(term.moves).toBe(1);
    term.selection = "picked";
    move(1);
    expect(term.moves).toBe(2);
    term.modes("l", 1003);
    move(0);
    expect(term.moves).toBe(3);
  });

  it("the listener goes with the terminal", () => {
    const gone = vi.spyOn(term.element, "removeEventListener");
    engine.dispose();
    expect(gone).toHaveBeenCalledWith("mousemove", expect.any(Function), true);
  });
});

describe("the clipboard keys", () => {
  it("a copy is clean text, counted from the column where the selection starts", () => {
    term.selection = "if (a) {  \n    b();\n  }";
    term.startCol = 2;
    press("c");
    expect(writeText).toHaveBeenLastCalledWith("if (a) {\n  b();\n}");
    press("C", { ctrlKey: true, shiftKey: true });
    expect(writeText).toHaveBeenCalledTimes(2);
    expect(writeText).toHaveBeenLastCalledWith("if (a) {\n  b();\n}");
  });

  it("Ctrl+Shift+C with nothing selected says so, with the way to select while the program has the mouse", () => {
    const copy = { ctrlKey: true, shiftKey: true };
    expect(press("C", copy)).toEqual({ toXterm: false, prevented: true });
    expect(engine.getState().transient).toBe("Nothing is selected");
    fullScreenAgent();
    press("C", copy);
    expect(engine.getState().transient).toBe("Nothing is selected. Shift-drag to select (Option-drag on Mac)");
    expect(seam.sent).toEqual([]);
    expect(writeText).not.toHaveBeenCalled();
  });

  it("Ctrl+V is the browser's paste, except in a full-screen program without the mouse", () => {
    const browsers = { toXterm: false, prevented: false };
    expect(press("v")).toEqual(browsers);
    fullScreenAgent();
    expect(press("v")).toEqual(browsers);
    term.modes("l", 1003);
    expect(press("v")).toEqual({ toXterm: true, prevented: false });
    expect(press("V", { ctrlKey: true, shiftKey: true })).toEqual(browsers);
  });
});

describe("a program's copy that the browser refused", () => {
  const says = (text: string): void => term.osc52(`c;${btoa(text)}`);

  it("is offered with a button, and the press writes it", async () => {
    engine.sendInput("y");
    allowed = false;
    says("from the program");
    await settle();
    expect(peekToasts()).toHaveLength(1);
    expect(peekToasts()[0]).toMatchObject({ kind: "info", msg: "The program copied text, but the browser did not allow it.", action: { label: "Copy" } });
    allowed = true;
    writeText.mockClear();
    peekToasts()[0].action!.onClick();
    await settle();
    expect(writeText.mock.calls).toEqual([["from the program"]]);
    expect(peekToasts().filter((t) => t.kind === "err")).toEqual([]);
  });

  it("the press gives the keyboard back to the terminal that had it, and to no other place", async () => {
    engine.sendInput("y");
    allowed = false;
    const button = document.createElement("button");
    document.body.appendChild(button);
    term.element.focus();
    says("one");
    await settle();
    button.focus();
    peekToasts()[0].action!.onClick();
    expect(document.activeElement).toBe(term.element);
    button.focus();
    says("two");
    await settle();
    peekToasts().filter((t) => t.action).at(-1)!.action!.onClick();
    expect(document.activeElement).toBe(button);
    button.remove();
  });

  it("a press that fails too says so", async () => {
    engine.sendInput("y");
    allowed = false;
    says("x");
    await settle();
    peekToasts()[0].action!.onClick();
    await settle();
    expect(peekToasts().at(-1)).toMatchObject({ kind: "err" });
  });

  it("the newest offer takes the place of the older one, and leaves with the terminal", async () => {
    engine.sendInput("y");
    allowed = false;
    says("one");
    await settle();
    says("two");
    await settle();
    expect(peekToasts()).toHaveLength(1);
    engine.detach(view);
    expect(peekToasts()).toEqual([]);
    engine.attach(view);
    says("three");
    await settle();
    expect(peekToasts()).toHaveLength(1);
    writeText.mockClear();
    peekToasts()[0].action!.onClick();
    expect(writeText.mock.calls).toEqual([["three"]]);
  });

  it("nothing is said of a copy that worked, of an empty one, or of one long after the last key", async () => {
    engine.sendInput("y");
    says("fine");
    await settle();
    allowed = false;
    says("");
    vi.setSystemTime(Date.now() + 10_001);
    says("late");
    await settle();
    expect(writeText.mock.calls).toEqual([["fine"]]);
    expect(peekToasts()).toEqual([]);
  });
});

describe("what the program copies can be quoted (QUOTE)", () => {
  const copied = (): string | undefined => engine.getState().programCopy?.text;

  it("Claude's form of the copy and omp's, which comes twice, are one copy each; it goes with the view", () => {
    engine.sendInput("y");
    expect(copied()).toBeUndefined();
    term.osc52(`;${btoa("from claude")}`);
    expect(copied()).toBe("from claude");
    term.osc52(`c;${btoa("from omp")}`);
    const first = engine.getState().programCopy;
    term.osc52(`c;${btoa("from omp")}`);
    expect(copied()).toBe("from omp");
    expect(engine.getState().programCopy).toBe(first);
    engine.detach(view);
    expect(copied()).toBeUndefined();
  });
});
