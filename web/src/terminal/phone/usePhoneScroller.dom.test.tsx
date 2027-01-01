// @vitest-environment jsdom
// FUPHONELINKS — a still tap on a URL in the Watch grid opens it; a pan, a long
// press, a slow press or a pinch never does; a wrapped URL opens whole, with no
// question first. The scroller never writes to the pty (it has no socket at all), so
// "sends nothing" is pinned by the tap not scrolling and not reaching xterm.

import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePhoneScroller, type ScrollTerm } from "./usePhoneScroller";
import type { IdLinkCtx } from "../idLinks";
import { takePressedLine } from "./pressedLine";
import { pageIs } from "./keyboard.testkit";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
let clock = 0;

// 40 columns x 10 rows of 10 x 10 px cells; the viewport shows buffer lines 2..11.
const COLS = 40;
const ROWS = 10;
const VIEWPORT_Y = 2;
const LINES: Array<[string, boolean]> = [
  ["", false],
  ["", false],
  ["see https://a.dev/x ok", false], // line 2 = screen row 0
  ["plain text", false],
  ["z".repeat(30) + "https://ex", false], // line 4 = screen row 2
  ["ample.com/q rest", true], // line 5 = screen row 3, a wrapped continuation
  ["", false],
  ["id 3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b ok", false], // line 7 = screen row 5 (UUID at cols 4-39)
  ["run d-12 now", false], // line 8 = screen row 6 (d-12 at cols 5-8)
  ["z".repeat(26) + " 3f2a9c1e-5b7d", false], // line 9 = screen row 7, a UUID wrapped over two rows
  ["-4e21-9a40-1c2d3e4f5a6b tail", true], // line 10 = screen row 8
];

/** `label`: the cells of screen row 1 ("plain text") are a labelled link to this address. */
function fakeTerm(opts: { alt?: boolean; label?: string } = {}) {
  const element = document.createElement("div");
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  screen.getBoundingClientRect = () =>
    ({ left: 0, top: 0, width: 400, height: 100, right: 400, bottom: 100, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  element.appendChild(screen);
  const active = {
    viewportY: VIEWPORT_Y,
    length: LINES.length,
    getLine: (y: number) => {
      const l = LINES[y];
      const getCell = (x: number) => ({ extended: { urlId: opts.label !== undefined && y === VIEWPORT_Y + 1 && x < l![0].length ? 7 : 0 } });
      return l ? { translateToString: () => l[0], isWrapped: l[1], getCell } : undefined;
    },
  };
  const scrollLines = vi.fn();
  const term = {
    rows: ROWS,
    cols: COLS,
    element,
    options: { fontSize: 12 },
    buffer: { active, normal: opts.alt ? {} : active },
    scrollLines,
    _core: { _oscLinkService: { getLinkData: (id: number) => (id === 7 ? { uri: opts.label } : undefined) } },
  };
  return { term: term as unknown as ScrollTerm, scrollLines };
}

let idLinksArg: (() => IdLinkCtx) | undefined;
let tapFocusArg: (() => void) | undefined;

function Harness(p: { term: ScrollTerm; onLongPress: () => void }) {
  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [vp, setVp] = useState<HTMLDivElement | null>(null);
  usePhoneScroller({ term: p.term, wrap, viewport: vp, onLongPress: p.onLongPress, ...(idLinksArg ? { idLinks: idLinksArg } : {}), ...(tapFocusArg ? { onTapFocus: tapFocusArg } : {}) });
  return createElement(
    "div",
    { className: "watch" },
    createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp })),
  );
}

function mount(term: ScrollTerm, onLongPress = vi.fn()) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(createElement(Harness, { term, onLongPress })));
  return onLongPress;
}

function ptr(type: string, id: number, x: number, y: number) {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, {
    pointerId: { value: id },
    clientX: { value: x },
    clientY: { value: y },
    pointerType: { value: "touch" },
    timeStamp: { value: clock },
  });
  act(() => {
    host!.querySelector("[data-kb-term-viewport]")!.dispatchEvent(ev);
  });
}

/** Pointer coordinates of the middle of a 1-based column on a screen row. */
const px = (x: number) => (x - 1) * 10 + 5;
const py = (row: number) => row * 10 + 5;

function tap(x: number, row: number, ms = 80) {
  ptr("pointerdown", 1, px(x), py(row));
  clock += ms;
  ptr("pointerup", 1, px(x), py(row));
}

const q = (sel: string) => host!.querySelector(sel) as HTMLElement | null;
let open: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  clock = 1000;
  idLinksArg = undefined;
  tapFocusArg = undefined;
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  open = vi.spyOn(window, "open").mockImplementation(() => null);
  takePressedLine();
});

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("FUPHONELINKS tap to open", () => {
  it("a still tap on a url opens it once, with noopener, and does not scroll or reach xterm", () => {
    const f = fakeTerm();
    mount(f.term);
    tap(7, 0);
    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith("https://a.dev/x", "_blank", "noopener,noreferrer");
    expect(f.scrollLines).not.toHaveBeenCalled();
  });

  it("a tap on a labelled link opens the address behind it, one with another scheme is plain text", () => {
    mount(fakeTerm({ label: "https://b.dev/real" }).term);
    tap(3, 1);
    expect(open.mock.calls).toEqual([["https://b.dev/real", "_blank", "noopener,noreferrer"]]);
    tap(12, 1);
    expect(open).toHaveBeenCalledTimes(1);
    act(() => root!.unmount());
    mount(fakeTerm({ label: "javascript:alert(1)" }).term);
    tap(3, 1);
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("a pointercancel on a url (a browser-cancelled gesture) opens nothing", () => {
    const f = fakeTerm();
    mount(f.term);
    ptr("pointerdown", 1, px(7), py(0));
    clock += 80;
    ptr("pointercancel", 1, px(7), py(0));
    expect(open).not.toHaveBeenCalled();
  });

  it("a finger that was down when the page went away does not make the next tap a pinch", () => {
    mount(fakeTerm().term);
    ptr("pointerdown", 9, px(7), py(1));
    act(() => pageIs("hidden"));
    tap(7, 0);
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("a tap beside the url, on plain text or on an empty row opens nothing", () => {
    mount(fakeTerm().term);
    tap(2, 0);
    tap(21, 0);
    tap(3, 1);
    tap(3, 9);
    expect(open).not.toHaveBeenCalled();
  });

  it("a pan (10 px or more) never opens", () => {
    const f = fakeTerm();
    mount(f.term);
    ptr("pointerdown", 1, px(7), py(0));
    ptr("pointermove", 1, px(7), py(0) + 12);
    clock += 80;
    ptr("pointerup", 1, px(7), py(0) + 12);
    expect(open).not.toHaveBeenCalled();
    ptr("pointerdown", 1, px(7), py(0));
    ptr("pointermove", 1, px(7) + 12, py(0));
    ptr("pointerup", 1, px(7) + 12, py(0));
    expect(open).not.toHaveBeenCalled();
  });

  it("a press of 550 ms or more is not a tap", () => {
    mount(fakeTerm().term);
    tap(7, 0, 550);
    expect(open).not.toHaveBeenCalled();
  });

  it("a long press opens Read, never the link", () => {
    vi.useFakeTimers();
    const onLong = mount(fakeTerm().term);
    ptr("pointerdown", 1, px(7), py(0));
    act(() => {
      vi.advanceTimersByTime(600);
    });
    clock += 600;
    ptr("pointerup", 1, px(7), py(0));
    expect(onLong).toHaveBeenCalledTimes(1);
    expect(open).not.toHaveBeenCalled();
  });

  it("a touch that stops a coasting fling is not a tap", () => {
    const f = fakeTerm();
    mount(f.term);
    ptr("pointerdown", 1, px(7), py(5));
    clock += 20;
    ptr("pointermove", 1, px(7), py(5) + 30);
    clock += 20;
    ptr("pointermove", 1, px(7), py(5) + 60);
    clock += 10;
    ptr("pointerup", 1, px(7), py(5) + 60);
    // The fling is still coasting (its frame has not run): the next touch stops it.
    tap(7, 0);
    expect(open).not.toHaveBeenCalled();
  });

  it("a pinch never opens a link, and the fingers lifting afterwards do not tap", () => {
    mount(fakeTerm().term);
    ptr("pointerdown", 1, px(7), py(0));
    ptr("pointerdown", 2, px(9), py(0));
    ptr("pointerup", 2, px(9), py(0));
    ptr("pointerup", 1, px(7), py(0));
    expect(open).not.toHaveBeenCalled();
  });

  it("a url wrapped across rows opens whole from each of its rows, with no question first", () => {
    mount(fakeTerm().term);
    tap(35, 2);
    tap(4, 3);
    expect(open.mock.calls).toEqual(Array(2).fill(["https://example.com/q", "_blank", "noopener,noreferrer"]));
    expect(q("button")).toBeNull();
  });
});

describe("FUPHONELINKS pressed row for Read", () => {
  it("a long press remembers the buffer line under the finger", () => {
    vi.useFakeTimers();
    mount(fakeTerm().term);
    ptr("pointerdown", 1, px(3), py(2));
    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(takePressedLine()).toBe(VIEWPORT_Y + 2);
    expect(takePressedLine()).toBeNull();
  });

  it("in the alternate screen there is no scrollback line to centre on", () => {
    vi.useFakeTimers();
    mount(fakeTerm({ alt: true }).term);
    ptr("pointerdown", 1, px(3), py(2));
    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(takePressedLine()).toBeNull();
  });
});

// PHIN0 - tap-to-focus for the direct-typing input. The keyboard is raised from the
// `click` the browser synthesizes after a still tap, so the touch handler must not cancel it.
describe("PHIN0 tap to focus", () => {
  function FocusHarness(p: { term: ScrollTerm; onTapFocus?: () => void; focusOn?: "click" | "pointerup" }) {
    const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
    const [vp, setVp] = useState<HTMLDivElement | null>(null);
    usePhoneScroller({
      term: p.term,
      wrap,
      viewport: vp,
      onLongPress: () => {},
      ...(p.onTapFocus ? { onTapFocus: p.onTapFocus } : {}),
      ...(p.focusOn ? { focusOn: p.focusOn } : {}),
    });
    return createElement(
      "div",
      { className: "watch" },
      createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp })),
    );
  }

  function mountFocus(p: { onTapFocus?: () => void; focusOn?: "click" | "pointerup"; term?: ScrollTerm }) {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const term = p.term ?? fakeTerm().term;
    act(() => root!.render(createElement(FocusHarness, { term, ...(p.onTapFocus ? { onTapFocus: p.onTapFocus } : {}), ...(p.focusOn ? { focusOn: p.focusOn } : {}) })));
  }

  const click = () =>
    act(() => {
      q("[data-kb-term-viewport]")!.dispatchEvent(at(new MouseEvent("click", { bubbles: true, cancelable: true })));
    });
  /** `ms`: when the finger caused it, by the page's clock. */
  const at = (ev: Event, ms = clock): Event => Object.defineProperty(ev, "timeStamp", { value: ms });

  const touch = (type: string) => {
    const ev = new Event(type, { bubbles: true, cancelable: true });
    act(() => {
      q("[data-kb-term-viewport]")!.dispatchEvent(ev);
    });
    return ev;
  };

  it("with onTapFocus the touch sequence is NOT cancelled, so the browser still synthesizes the click", () => {
    mountFocus({ onTapFocus: vi.fn() });
    for (const t of ["touchstart", "touchmove", "touchend"]) expect(touch(t).defaultPrevented).toBe(false);
  });

  it("without onTapFocus the touch sequence is cancelled exactly as before", () => {
    mountFocus({});
    for (const t of ["touchstart", "touchmove", "touchend"]) expect(touch(t).defaultPrevented).toBe(true);
  });

  it("touch events still stop at the viewport (xterm never sees them)", () => {
    mountFocus({ onTapFocus: vi.fn() });
    const above = vi.fn();
    host!.addEventListener("touchend", above);
    touch("touchend");
    expect(above).not.toHaveBeenCalled();
  });

  it("a still tap off any URL focuses from the click, once", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    tap(3, 1);
    expect(focus).not.toHaveBeenCalled(); // nothing at pointerup: the click is the gesture
    clock += 30;
    click();
    expect(focus).toHaveBeenCalledTimes(1);
    click(); // the flag is consumed
    expect(focus).toHaveBeenCalledTimes(1);
  });

  it("a click that comes late, or with no tap before it, focuses nothing", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    click();
    tap(3, 1);
    clock += 500;
    click();
    expect(focus).not.toHaveBeenCalled();
  });

  it("a click of a quick finger that a busy page handles late still focuses (the page was just shown again)", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    tap(3, 1);
    const click = at(new MouseEvent("click", { bubbles: true }), clock + 5);
    clock += 900;
    act(() => void q("[data-kb-term-viewport]")!.dispatchEvent(click));
    expect(focus).toHaveBeenCalledTimes(1);
  });

  it("the mouse press that a browser makes of a tap moves no focus; a real mouse's does", () => {
    mountFocus({ onTapFocus: vi.fn() });
    const press = (): boolean => {
      const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
      act(() => void q("[data-kb-term-viewport]")!.dispatchEvent(ev));
      return ev.defaultPrevented;
    };
    expect(press()).toBe(false);
    tap(3, 1);
    expect(press()).toBe(true);
  });

  it("a tap on a labelled link opens it and does not focus", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus, term: fakeTerm({ label: "https://b.dev/real" }).term });
    tap(3, 1);
    click();
    expect(open).toHaveBeenCalledTimes(1);
    expect(focus).not.toHaveBeenCalled();
  });

  it("a tap on a URL opens it and does not focus", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    tap(7, 0);
    clock += 30;
    click();
    expect(open).toHaveBeenCalledTimes(1);
    expect(focus).not.toHaveBeenCalled();
  });

  it("a drag never focuses", () => {
    const focus = vi.fn();
    const f = fakeTerm();
    mountFocus({ onTapFocus: focus, term: f.term });
    ptr("pointerdown", 1, px(3), py(1));
    clock += 60;
    ptr("pointermove", 1, px(3), py(1) + 40);
    clock += 60;
    ptr("pointerup", 1, px(3), py(1) + 40);
    clock += 10;
    click();
    expect(focus).not.toHaveBeenCalled();
  });

  it("a long press never focuses", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    ptr("pointerdown", 1, px(3), py(1));
    clock += 700;
    ptr("pointerup", 1, px(3), py(1));
    click();
    expect(focus).not.toHaveBeenCalled();
  });

  it("a new touch disarms an earlier tap's click", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus });
    tap(3, 1);
    ptr("pointerdown", 1, px(3), py(1));
    click();
    expect(focus).not.toHaveBeenCalled();
  });

  it("focusOn pointerup calls at the pointerup and the click adds nothing", () => {
    const focus = vi.fn();
    mountFocus({ onTapFocus: focus, focusOn: "pointerup" });
    tap(3, 1);
    expect(focus).toHaveBeenCalledTimes(1);
    click();
    expect(focus).toHaveBeenCalledTimes(1);
  });
});

// PHIN1 - onManual tells the cursor-follow that the operator is moving the view by hand.
describe("PHIN1 onManual", () => {
  function ManualHarness(p: { term: ScrollTerm; onManual?: () => void }) {
    const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
    const [vp, setVp] = useState<HTMLDivElement | null>(null);
    usePhoneScroller({ term: p.term, wrap, viewport: vp, onLongPress: () => {}, ...(p.onManual ? { onManual: p.onManual } : {}) });
    return createElement(
      "div",
      { className: "watch" },
      createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp })),
    );
  }

  function mountManual(onManual?: () => void) {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(createElement(ManualHarness, { term: fakeTerm().term, ...(onManual ? { onManual } : {}) })));
  }

  it("a vertical drag calls it once the axis locks, not before", () => {
    const manual = vi.fn();
    mountManual(manual);
    ptr("pointerdown", 1, px(3), py(5));
    ptr("pointermove", 1, px(3), py(5) + 2);
    expect(manual).not.toHaveBeenCalled();
    ptr("pointermove", 1, px(3), py(5) + 40);
    expect(manual).toHaveBeenCalled();
  });

  it("a horizontal drag calls it", () => {
    const manual = vi.fn();
    mountManual(manual);
    ptr("pointerdown", 1, px(3), py(5));
    ptr("pointermove", 1, px(3) + 40, py(5));
    expect(manual).toHaveBeenCalled();
  });

  it("a pinch calls it", () => {
    const manual = vi.fn();
    mountManual(manual);
    ptr("pointerdown", 1, px(7), py(0));
    ptr("pointerdown", 2, px(9), py(0));
    expect(manual).not.toHaveBeenCalled();
    ptr("pointermove", 2, px(30), py(0));
    expect(manual).toHaveBeenCalled();
  });

  it("a still tap never calls it", () => {
    const manual = vi.fn();
    mountManual(manual);
    tap(3, 1);
    tap(3, 1, 300);
    expect(manual).not.toHaveBeenCalled();
  });

  it("a long press never calls it", () => {
    vi.useFakeTimers();
    const manual = vi.fn();
    mountManual(manual);
    ptr("pointerdown", 1, px(3), py(1));
    act(() => {
      vi.advanceTimersByTime(700);
    });
    clock += 700;
    ptr("pointerup", 1, px(3), py(1));
    expect(manual).not.toHaveBeenCalled();
  });

  it("without onManual a drag and a pinch still work (the scroller is unchanged)", () => {
    mountManual();
    ptr("pointerdown", 1, px(3), py(5));
    ptr("pointermove", 1, px(3), py(5) + 40);
    ptr("pointerup", 1, px(3), py(5) + 40);
    ptr("pointerdown", 1, px(7), py(0));
    ptr("pointerdown", 2, px(9), py(0));
    ptr("pointermove", 2, px(30), py(0));
    ptr("pointerup", 2, px(30), py(0));
    ptr("pointerup", 1, px(7), py(0));
  });
});

describe("TERMLINKS tap on an id token", () => {
  const UUID = "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b";
  const gates = (dispatchEnabled: boolean, boundSid: string = "11111111-2222-4333-8444-555555555555") => {
    idLinksArg = () => ({ dispatchEnabled, boundSid: boundSid || undefined });
  };

  it("a still tap on a UUID opens its session page in a new tab", () => {
    gates(false, "");
    const f = fakeTerm();
    mount(f.term);
    tap(10, 5);
    expect(open).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledWith(`/sessions/${UUID}`, "_blank", "noopener,noreferrer");
    expect(f.scrollLines).not.toHaveBeenCalled();
  });

  it("a still tap on d-N opens the board filtered by the verified session when the gates are on", () => {
    gates(true);
    mount(fakeTerm().term);
    tap(6, 6);
    expect(open).toHaveBeenCalledTimes(1);
    const [go, target, features] = open.mock.calls[0] as string[];
    expect(go).toMatch(/^\/dispatch/);
    expect(go).toContain("11111111-2222-4333-8444-555555555555");
    expect([target, features]).toEqual(["_blank", "noopener,noreferrer"]);
  });

  it("with dispatch off, or no verified binding, d-N is not a link (the tap falls through to focus)", () => {
    const focus = vi.fn();
    tapFocusArg = focus;
    const click = () =>
      act(() => {
        q("[data-kb-term-viewport]")!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      });
    gates(false);
    mount(fakeTerm().term);
    tap(6, 6);
    click();
    expect(open).not.toHaveBeenCalled();
    expect(focus).toHaveBeenCalledTimes(1);
    act(() => root?.unmount());
    host?.remove();
    gates(true, "");
    mount(fakeTerm().term);
    tap(6, 6);
    click();
    expect(open).not.toHaveBeenCalled();
    expect(focus).toHaveBeenCalledTimes(2);
  });

  it("a tap on a d-N link that opens does not also focus", () => {
    const focus = vi.fn();
    tapFocusArg = focus;
    gates(true);
    mount(fakeTerm().term);
    tap(6, 6);
    act(() => {
      q("[data-kb-term-viewport]")!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    expect(open).toHaveBeenCalledTimes(1);
    expect(focus).not.toHaveBeenCalled();
  });

  it("without the idLinks arg a UUID is inert (URLs only, as before)", () => {
    mount(fakeTerm().term);
    tap(10, 5);
    expect(open).not.toHaveBeenCalled();
  });

  it("a UUID wrapped over two rows opens, with no question first", () => {
    gates(false, "");
    mount(fakeTerm().term);
    tap(35, 7);
    expect(open.mock.calls).toEqual([[`/sessions/${UUID}`, "_blank", "noopener,noreferrer"]]);
  });

  it("a drag over a token never opens", () => {
    gates(false, "");
    mount(fakeTerm().term);
    ptr("pointerdown", 1, px(10), py(5));
    ptr("pointermove", 1, px(10), py(5) + 14);
    clock += 80;
    ptr("pointerup", 1, px(10), py(5) + 14);
    expect(open).not.toHaveBeenCalled();
  });
});

// A full-screen omp does nothing with a click on an address, so there a tap opens it.
describe("a tap on the alternate screen", () => {
  let sent: string[] = [];

  function AltHarness(p: { term: ScrollTerm; agentOnAlt?: boolean; onTapFocus: () => void }) {
    const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
    const [vp, setVp] = useState<HTMLDivElement | null>(null);
    usePhoneScroller({
      term: p.term,
      wrap,
      viewport: vp,
      onLongPress: () => {},
      onAltInput: (b) => void sent.push(b),
      altState: () => ({ alt: true, mouse: "any", sgr: true }),
      onTapFocus: p.onTapFocus,
      ...(p.agentOnAlt === undefined ? {} : { agentOnAlt: p.agentOnAlt }),
    });
    return createElement(
      "div",
      { className: "watch" },
      createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp })),
    );
  }

  function mountAlt(agentOnAlt?: boolean) {
    sent = [];
    const onTapFocus = vi.fn();
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(createElement(AltHarness, { term: fakeTerm({ alt: true }).term, onTapFocus, ...(agentOnAlt === undefined ? {} : { agentOnAlt }) })));
    return onTapFocus;
  }
  const click = () => act(() => void q("[data-kb-term-viewport]")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));

  it("the agent's own: a tap on an address opens it, sends no click and asks for no keyboard", () => {
    const focus = mountAlt(true);
    tap(7, 0);
    click();
    expect(open.mock.calls).toEqual([["https://a.dev/x", "_blank", "noopener,noreferrer"]]);
    expect(sent).toEqual([]);
    expect(focus).not.toHaveBeenCalled();
  });

  it("the agent's own: an address over two rows opens whole, and still sends no click", () => {
    mountAlt(true);
    tap(4, 3);
    expect(open.mock.calls).toEqual([["https://example.com/q", "_blank", "noopener,noreferrer"]]);
    expect(sent).toEqual([]);
  });

  it("the agent's own: a tap beside the address is its click, as before", () => {
    const focus = mountAlt(true);
    tap(2, 0);
    click();
    expect(open).not.toHaveBeenCalled();
    expect(sent).toEqual(["\x1b[<0;2;1M\x1b[<0;2;1m"]);
    expect(focus).toHaveBeenCalledTimes(1);
  });

  it.each([undefined, false])("another program (agentOnAlt %s) gets every tap, on an address too", (own) => {
    mountAlt(own);
    tap(7, 0);
    expect(open).not.toHaveBeenCalled();
    expect(sent).toEqual(["\x1b[<0;7;1M\x1b[<0;7;1m"]);
  });
});
