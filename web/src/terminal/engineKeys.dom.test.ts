// @vitest-environment jsdom
// The agent's own chords, and what a link does and says: the engine is the real one, over a fake xterm.

import type { IBufferRange, ILinkHandler } from "@xterm/xterm";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

interface FakeTerm {
  element: HTMLElement;
  buf: { type: string };
  rows: string[];
  keyHandler: (ev: KeyboardEvent) => boolean;
  options: { linkHandler?: ILinkHandler | null };
  links: { provideLinks(y: number, cb: (l?: FakeLink[]) => void): void };
}
interface FakeLink {
  text: string;
  hover(): void;
  leave(): void;
}
const seam = vi.hoisted(() => ({
  terms: [] as unknown[],
  onProfile: null as null | ((p: unknown) => void),
  onState: null as null | ((s: unknown) => void),
  sent: [] as unknown[],
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 40;
    options: Record<string, unknown>;
    element: HTMLElement | undefined;
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    rows: string[] = [];
    buf = { type: "normal", viewportY: 0, baseY: 0 };
    keyHandler: (ev: KeyboardEvent) => boolean = () => true;
    links: unknown = null;
    parser = {
      registerCsiHandler: () => ({ dispose() {} }),
      registerOscHandler: () => ({ dispose() {} }),
      registerEscHandler: () => ({ dispose() {} }),
    };
    constructor(o: Record<string, unknown>) {
      this.options = { ...o };
      seam.terms.push(this);
    }
    get buffer() {
      const text = this.rows;
      const active = {
        ...this.buf,
        length: text.length,
        getLine: (y: number) => (text[y] === undefined ? undefined : { translateToString: () => text[y], isWrapped: false }),
      };
      return { active, normal: active };
    }
    open(host: HTMLElement): void {
      this.element = document.createElement("div");
      host.appendChild(this.element);
    }
    attachCustomKeyEventHandler(h: (ev: KeyboardEvent) => boolean): void {
      this.keyHandler = h;
    }
    registerLinkProvider(p: unknown): void {
      this.links = p;
    }
    hasSelection(): boolean {
      return false;
    }
    loadAddon(): void {}
    onData(): void {}
    onBinary(): void {}
    onScroll(): void {}
    onWriteParsed(): void {}
    onBell(): void {}
    onTitleChange(): void {}
    write(): void {}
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
vi.mock("./gfx", () => ({ attachGfx: () => ({ dispose() {}, markLive() {}, onReset() {}, onFullJoin() {}, onGfxReset() {}, onImageDef() {}, notifyMetricsChanged() {}, setTheme() {}, media: {} }) }));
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
      constructor(opts: { callbacks: { onProfile(p: unknown): void; onState(s: unknown): void } }) {
        super();
        seam.onProfile = opts.callbacks.onProfile;
        seam.onState = opts.callbacks.onState;
      }
      sendInput(d: string | Uint8Array): boolean {
        seam.sent.push(d);
        return true;
      }
    },
  };
});

import { NO_AGENT_KEYS } from "./agentKeys";
import { IDLE_FACTS, TermEngine, type EngineView } from "./engine";
import { agentKeysNow } from "./harnessCaps";
import { LINK_DEFER_MS } from "./linkClick";
import { noteAttached, resetJustAttached, useJustAttached } from "./files/justAttachedStore";
import { renderHook } from "@testing-library/react";

const PROFILE = {
  t: "profile", xterm: "", serialize: "", width: "", image: "", cols: 40, rows: 30, scrollback: 50_000,
  scroll_on_erase_in_display: true, cell_px_w: 8, cell_px_h: 17, theme: null,
};

let host: HTMLElement;
let engine: TermEngine;
let term: FakeTerm;
let harness = "omp";
let renderer: "fullscreen" | undefined;
let covered = false;
const moveReader = vi.fn();

beforeEach(() => {
  seam.terms.length = 0;
  seam.sent.length = 0;
  harness = "omp";
  renderer = undefined;
  covered = false;
  moveReader.mockClear();
  host = document.createElement("div");
  document.body.appendChild(host);
  const view: EngineView = {
    host: () => host,
    refit: () => {},
    refitPending: () => {},
    offset: () => {},
    refreshTerms: () => {},
    openPicture: () => {},
    bell: () => {},
    idLinks: () => ({ dispatchEnabled: false, boundSid: undefined }),
    agentKeys: (alt) => agentKeysNow(harness, renderer, alt),
    covered: () => covered,
    coveredTo: () => null,
    moveReader,
    pickedInReader: () => false,
  };
  engine = new TermEngine("aaaa", "desktop");
  engine.attach(view);
  seam.onProfile!(PROFILE);
  seam.onState!({ ...IDLE_FACTS.state, phase: "live", caption: "live" });
  term = seam.terms[0] as FakeTerm;
});
afterEach(() => {
  engine.dispose();
  host.remove();
});

/** One press as xterm asks about it: keydown, keypress, keyup. */
function press(key: string, mods: KeyboardEventInit = { ctrlKey: true }): { toXterm: boolean[]; prevented: boolean } {
  const down = new KeyboardEvent("keydown", { key, cancelable: true, ...mods });
  const toXterm = [term.keyHandler(down)];
  for (const type of ["keypress", "keyup"]) toXterm.push(term.keyHandler(new KeyboardEvent(type, { key, cancelable: true, ...mods })));
  return { toXterm, prevented: down.defaultPrevented };
}

const SHIFT: KeyboardEventInit = { ctrlKey: true, shiftKey: true };
const CHORDS: Array<[string, KeyboardEventInit, string]> = [
  ["Enter", { ctrlKey: true }, "\x1b[13;5u"],
  ["Backspace", { ctrlKey: true }, "\x1b[127;5u"],
  ["O", SHIFT, "\x1b[111;6u"],
  ["P", SHIFT, "\x1b[112;6u"],
];
const TAKEN = { toXterm: [false, false, false], prevented: true };
const XTERMS = { toXterm: [true, true, true], prevented: false };

describe("the picture that was just attached", () => {
  it.each([
    ["Enter", "\r", true],
    ["omp's Ctrl+Enter", "\x1b[13;5u", true],
    ["a new line in the message", "\x1b[13;2u", false],
    ["a letter", "a", false],
  ])("%s: it goes with the message", (_what, bytes, goes) => {
    noteAttached("aaaa", [{ path: "/up/a.png", bytes: 1 }]);
    noteAttached("bbbb", [{ path: "/up/b.png", bytes: 1 }]);
    engine.sendInput(bytes);
    expect(renderHook(() => useJustAttached("aaaa")).result.current === null).toBe(goes);
    expect(renderHook(() => useJustAttached("bbbb")).result.current).not.toBeNull();
    resetJustAttached();
  });
});

describe("the agent's own chords", () => {
  it.each(CHORDS)("omp: %s %j goes out once, on the keydown, and xterm hears nothing of the press", (key, mods, bytes) => {
    expect(press(key, mods)).toEqual(TAKEN);
    expect(seam.sent).toEqual([bytes]);
  });

  it.each(["claude", "codex", "shell"])("%s: they are xterm's, as before", (h) => {
    harness = h;
    for (const [key, mods] of CHORDS) expect(press(key, mods), key).toEqual(XTERMS);
    expect(seam.sent).toEqual([]);
  });

  it("Shift+Enter is the same for every program", () => {
    for (const h of ["omp", "claude", "shell"]) {
      harness = h;
      seam.sent.length = 0;
      expect(press("Enter", { shiftKey: true }), h).toEqual(TAKEN);
      expect(seam.sent, h).toEqual(["\x1b[13;2u"]);
    }
  });

  it("an editor that lies over omp keeps its keys; a full-screen omp is the agent itself", () => {
    term.buf.type = "alternate";
    expect(press("Enter")).toEqual(XTERMS);
    expect(seam.sent).toEqual([]);
    renderer = "fullscreen";
    expect(press("Enter")).toEqual(TAKEN);
    expect(seam.sent).toEqual(["\x1b[13;5u"]);
  });

  it("while the conversation covers the terminal its scroll keys still move it, and the chords still go to the prompt", () => {
    covered = true;
    press("PageUp", { shiftKey: true });
    expect(moveReader.mock.calls).toEqual([["pageUp"]]);
    expect(seam.sent).toEqual([]);
    press("Enter");
    expect(seam.sent).toEqual(["\x1b[13;5u"]);
  });

  it("Ctrl+C stays ^C, and nothing is taken where the panel names no chord", () => {
    expect(press("c").toXterm[0]).toBe(true);
    expect(agentKeysNow("claude", undefined, false)).toBe(NO_AGENT_KEYS);
  });
});

describe("the tooltip of a link", () => {
  const over = (row: number): FakeLink => {
    let found: FakeLink[] | undefined;
    term.links.provideLinks(row, (l) => (found = l));
    return found![0];
  };

  it("shows the whole of an address that the program broke, on each of its rows", () => {
    term.rows = [" https://a.dev/aaaaaaaaaaaaaaaaaaaaaaaaa", " bbb end"];
    const whole = "https://a.dev/aaaaaaaaaaaaaaaaaaaaaaaaabbb";
    for (const row of [1, 2]) {
      const l = over(row);
      expect(l.text).toBe(whole);
      l.hover();
      expect(term.element.title).toBe(`${whole}\nClick to open (Ctrl+click also works)`);
      l.leave();
      expect(term.element.title).toBe("");
    }
  });

  it("is the hint alone for one on a single row", () => {
    term.rows = ["see https://a.dev/x now"];
    over(1).hover();
    expect(term.element.title).toBe("Click to open (Ctrl+click also works)");
  });
});

describe("a labelled link (OSC 8)", () => {
  const range: IBufferRange = { start: { x: 1, y: 1 }, end: { x: 4, y: 1 } };
  const press = (uri: string, mods: MouseEventInit = {}): void =>
    term.options.linkHandler!.activate(new MouseEvent("mouseup", { detail: 1, ...mods }), uri, range);

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("opens in a new tab like any other link, and no dialog asks first", () => {
    vi.useFakeTimers();
    const asked = vi.spyOn(window, "confirm").mockReturnValue(true);
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    press("https://a.dev/x");
    vi.advanceTimersByTime(LINK_DEFER_MS);
    press("https://a.dev/y", { ctrlKey: true });
    expect(open.mock.calls).toEqual([
      ["https://a.dev/x", "_blank", "noopener,noreferrer"],
      ["https://a.dev/y", "_blank", "noopener,noreferrer"],
    ]);
    expect(asked).not.toHaveBeenCalled();
  });

  it("another scheme opens nothing", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    expect(term.options.linkHandler!.allowNonHttpProtocols).toBeFalsy();
    for (const uri of ["javascript:alert(1)", "file:///etc/hosts", "data:text/html,x"]) press(uri, { ctrlKey: true });
    expect(open).not.toHaveBeenCalled();
  });

  it("the tooltip shows the address, which the label may not", () => {
    term.options.linkHandler!.hover!(new MouseEvent("mousemove"), "https://a.dev/x", range);
    expect(term.element.title).toBe("https://a.dev/x\nClick to open (Ctrl+click also works)");
    term.options.linkHandler!.leave!(new MouseEvent("mousemove"), "https://a.dev/x", range);
    expect(term.element.title).toBe("");
  });
});
