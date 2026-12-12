// @vitest-environment jsdom
// ALTSCREEN1 - touch on the alternate screen goes to the PROGRAM: a drag is SGR
// wheel reports (mouse tracking on) or PgUp/PgDn (off), a still tap is a click
// report; the normal screen keeps scrolling the buffer.

import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePhoneScroller, type ScrollTerm } from "./usePhoneScroller";
import { takePressedLine } from "./pressedLine";
import type { AltState } from "../altState";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
let clock = 0;

// 40 x 10 cells of 10 x 10 px.
const COLS = 40;
const ROWS = 10;

function fakeTerm() {
  const element = document.createElement("div");
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  screen.getBoundingClientRect = () =>
    ({ left: 0, top: 0, width: 400, height: 100, right: 400, bottom: 100, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  element.appendChild(screen);
  const active = {
    viewportY: 0,
    length: 10,
    getLine: (y: number) => (y === 0 ? { translateToString: () => "see https://a.dev/x ok", isWrapped: false } : undefined),
  };
  const scrollLines = vi.fn();
  const term = { rows: ROWS, cols: COLS, element, options: { fontSize: 12 }, buffer: { active, normal: active }, scrollLines };
  return { term: term as unknown as ScrollTerm, scrollLines };
}

function Harness(p: { term: ScrollTerm; alt: AltState; send: (b: string) => void; onLongPress: () => void }) {
  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [vp, setVp] = useState<HTMLDivElement | null>(null);
  usePhoneScroller({
    term: p.term,
    wrap,
    viewport: vp,
    onLongPress: p.onLongPress,
    onAltInput: p.send,
    altState: () => p.alt,
  });
  return createElement(
    "div",
    { className: "watch" },
    createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp })),
  );
}

function mount(alt: AltState) {
  const f = fakeTerm();
  const sent: string[] = [];
  const onLongPress = vi.fn();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(createElement(Harness, { term: f.term, alt, send: (b) => void sent.push(b), onLongPress })));
  return { ...f, sent, onLongPress };
}

function ptr(type: string, id: number, x: number, y: number) {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, {
    pointerId: { value: id },
    clientX: { value: x },
    clientY: { value: y },
    pointerType: { value: "touch" },
  });
  act(() => {
    host!.querySelector("[data-kb-term-viewport]")!.dispatchEvent(ev);
  });
}

const px = (col: number) => (col - 1) * 10 + 5;
const py = (row: number) => row * 10 + 5;

function drag(fromCol: number, fromRow: number, dyPx: number) {
  ptr("pointerdown", 1, px(fromCol), py(fromRow));
  clock += 20;
  ptr("pointermove", 1, px(fromCol), py(fromRow) + dyPx);
}

let open: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  clock = 1000;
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

const ALT_MOUSE: AltState = { alt: true, mouse: "drag", sgr: true };

describe("ALTSCREEN1 phone touch on the alternate screen", () => {
  it("a downward drag with SGR mouse on is wheel-up reports at the touch cell, no scrollLines", () => {
    const f = mount(ALT_MOUSE);
    drag(4, 5, 30);
    // 30 px / 10 px cells = 3 lines; the finger ended on col 4, row index 8 (1-based 9)
    expect(f.sent).toEqual(["\x1b[<64;4;9M", "\x1b[<64;4;9M", "\x1b[<64;4;9M"]);
    expect(f.scrollLines).not.toHaveBeenCalled();
  });

  it("an upward drag is wheel-down", () => {
    const f = mount(ALT_MOUSE);
    drag(4, 5, -20);
    expect(f.sent).toEqual(["\x1b[<65;4;4M", "\x1b[<65;4;4M"]);
  });

  it("with no mouse tracking a drag is PgUp / PgDn, one per half screen of travel", () => {
    const f = mount({ alt: true, mouse: "none", sgr: false });
    drag(4, 2, 60); // 6 lines, a page is 5
    expect(f.sent).toEqual(["\x1b[5~"]);
    expect(f.scrollLines).not.toHaveBeenCalled();
  });

  it("with no mouse tracking an upward drag is PgDn", () => {
    const f = mount({ alt: true, mouse: "none", sgr: false });
    drag(4, 7, -50); // 5 lines the other way
    expect(f.sent).toEqual(["\x1b[6~"]);
    expect(f.scrollLines).not.toHaveBeenCalled();
  });

  it("a still tap with mouse on is a click report and opens no link", () => {
    const f = mount(ALT_MOUSE);
    ptr("pointerdown", 1, px(7), py(0));
    clock += 80;
    ptr("pointerup", 1, px(7), py(0));
    expect(f.sent).toEqual(["\x1b[<0;7;1M\x1b[<0;7;1m"]);
    expect(open).not.toHaveBeenCalled();
  });

  it("a long press fires Read's callback (the host decides) and sends no click on release", () => {
    vi.useFakeTimers();
    const f = mount(ALT_MOUSE);
    ptr("pointerdown", 1, px(7), py(3));
    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(f.onLongPress).toHaveBeenCalledTimes(1);
    ptr("pointerup", 1, px(7), py(3));
    expect(f.sent).toEqual([]);
  });

  it("on the alternate screen with no mouse a tap still opens a link and sends nothing", () => {
    const f = mount({ alt: true, mouse: "none", sgr: false });
    ptr("pointerdown", 1, px(7), py(0));
    clock += 80;
    ptr("pointerup", 1, px(7), py(0));
    expect(open).toHaveBeenCalledTimes(1);
    expect(f.sent).toEqual([]);
  });

  it("on the normal screen the same drag scrolls the buffer and sends nothing", () => {
    const f = mount({ alt: false, mouse: "drag", sgr: true });
    drag(4, 5, 30);
    expect(f.scrollLines).toHaveBeenCalledWith(-3);
    expect(f.sent).toEqual([]);
  });
});
