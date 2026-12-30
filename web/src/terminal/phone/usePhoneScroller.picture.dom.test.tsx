// @vitest-environment jsdom
// A touch on a terminal picture: a tap opens it, every other gesture does what it does over text.
// The real picture layer runs on the same element as the scroller. The browser retargets the events
// of a captured pointer, so after the press each event goes to the viewport, never to the screen.

import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Terminal } from "@xterm/xterm";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePhoneScroller, type PhoneScrollerArgs, type ScrollTerm } from "./usePhoneScroller";
import { attachGfx, type GfxHandle, type OpenPicture } from "../gfx/attach";
import { FakeTerm } from "../gfx/fakeTerm";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ID = 0x010203;
const SHA = "a".repeat(64);
/** The picture on screen; the terminal is 200 x 200 px, 20 columns by 10 rows. */
const PIC = { left: 20, top: 20, right: 60, bottom: 80 };
const ON = { x: 40, y: 50 };
const OFF = { x: 150, y: 150 };

let root: Root | null = null;
let host: HTMLElement;
let gfx: GfxHandle;
let opened: OpenPicture[];

type Extra = Pick<PhoneScrollerArgs, "onTapFocus" | "onAltInput" | "altState" | "agentOnAlt">;

function Harness(p: { term: ScrollTerm; onLongPress: () => void; extra: Extra }) {
  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [vp, setVp] = useState<HTMLDivElement | null>(null);
  usePhoneScroller({ term: p.term, wrap, viewport: vp, onLongPress: p.onLongPress, ...p.extra });
  return createElement("div", { ref: setWrap }, createElement("div", { "data-kb-term-viewport": "", ref: setVp }));
}

async function setup(extra: Extra = {}) {
  const fake = new FakeTerm(20, 10);
  gfx = attachGfx(fake.asTerm() as unknown as Terminal, {
    compact: false,
    bg: "#000000",
    onOpenPicture: (p) => opened.push(p),
    fetchImpl: (() => Promise.resolve(new Response(new Uint8Array(4), { status: 200 }))) as typeof fetch,
    mediaOptions: {
      createObjectURL: () => "blob:test/pic",
      revokeObjectURL: () => {},
      decode: () => Promise.resolve(),
      sleep: () => Promise.resolve(),
    },
    measure: () => ({ cw: 10, ch: 20, dpr: 1 }),
    requestFrame: () => 0,
    cancelFrame: () => {},
  });
  gfx.markLive();
  gfx.onImageDef({
    t: "imagedef", seq: 1, id: ID, gen: 1, sha256: SHA, mime: "image/png", w: 400, h: 200, cols: 4, rows: 3, offset: 0,
  });
  await vi.advanceTimersByTimeAsync(0);
  fake.picture(ID, 1, 2, 4, 3);
  gfx.renderer.render();

  const scrollLines = vi.fn();
  const active = { viewportY: 0 };
  const term = { rows: 10, cols: 20, element: fake.element, options: { fontSize: 12 }, buffer: { active, normal: active }, scrollLines };
  const onLongPress = vi.fn();
  act(() => root!.render(createElement(Harness, { term: term as unknown as ScrollTerm, onLongPress, extra })));
  viewport().appendChild(fake.element);
  return { fake, scrollLines, onLongPress };
}

const viewport = (): HTMLElement => host.querySelector<HTMLElement>("[data-kb-term-viewport]")!;

function fire(type: string, at: { x: number; y: number }, id = 1): Event {
  const ev = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(ev, { pointerId: { value: id }, clientX: { value: at.x }, clientY: { value: at.y } });
  const target = type === "pointerdown" ? viewport().querySelector(".xterm-screen")! : viewport();
  act(() => void target.dispatchEvent(ev));
  return ev;
}

const wait = (ms: number): void => act(() => void vi.advanceTimersByTime(ms));

function tap(at: { x: number; y: number }): { touchend: Event } {
  fire("pointerdown", at);
  wait(80);
  fire("pointerup", at);
  return { touchend: fire("touchend", at) };
}

beforeEach(() => {
  vi.useFakeTimers();
  opened = [];
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const r = this.classList.contains("kbgfx-clip") ? PIC : { left: 0, top: 0, right: 200, bottom: 200 };
    return { ...r, x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top } as DOMRect;
  });
});

afterEach(() => {
  act(() => root?.unmount());
  gfx.dispose();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("touch on a terminal picture", () => {
  it("a tap opens it once, asks for no keyboard, and leaves no click to land on the viewer", async () => {
    const onTapFocus = vi.fn();
    const s = await setup({ onTapFocus });
    const { touchend } = tap(ON);
    expect(touchend.defaultPrevented).toBe(true);
    fire("click", ON);
    wait(50);
    expect(opened).toEqual([{ id: ID, sha: SHA, mime: "image/png", w: 400, h: 200 }]);
    expect(onTapFocus).not.toHaveBeenCalled();
    expect(s.scrollLines).not.toHaveBeenCalled();
  });

  it("a tap beside it, also right after one on it, asks for the keyboard as over text", async () => {
    const onTapFocus = vi.fn();
    await setup({ onTapFocus });
    tap(ON);
    wait(50);
    const { touchend } = tap(OFF);
    expect(touchend.defaultPrevented).toBe(false);
    fire("click", OFF);
    wait(50);
    expect(opened).toHaveLength(1);
    expect(onTapFocus).toHaveBeenCalledTimes(1);
  });

  it("a drag that starts on it scrolls and opens nothing", async () => {
    const s = await setup();
    fire("pointerdown", ON);
    wait(30);
    fire("pointermove", { x: ON.x, y: ON.y - 40 });
    // Held, so that the release does not fling.
    wait(200);
    fire("pointerup", { x: ON.x, y: ON.y - 40 });
    wait(50);
    // 40 px of 20 px rows.
    expect(s.scrollLines.mock.calls.reduce((n, [lines]) => n + (lines as number), 0)).toBe(2);
    expect(opened).toEqual([]);
  });

  it("a long press opens Read, not the picture", async () => {
    const s = await setup();
    fire("pointerdown", ON);
    wait(520);
    fire("pointerup", ON);
    wait(50);
    expect(s.onLongPress).toHaveBeenCalledTimes(1);
    expect(opened).toEqual([]);
  });

  it("a pinch opens nothing, whichever finger is lifted last", async () => {
    await setup();
    for (const [first, last] of [[1, 2], [2, 1]]) {
      fire("pointerdown", ON, 1);
      fire("pointerdown", { x: ON.x + 10, y: ON.y }, 2);
      wait(40);
      fire("pointerup", ON, first);
      fire("pointerup", ON, last);
      wait(50);
    }
    expect(opened).toEqual([]);
  });

  it.each([false, true])("a program with the mouse still gets its click, and the picture opens as from a mouse (the agent's own screen: %s)", async (agentOnAlt) => {
    const sent: string[] = [];
    await setup({ onAltInput: (b) => void sent.push(b), altState: () => ({ alt: true, mouse: "drag", sgr: true }), agentOnAlt });
    tap(ON);
    wait(50);
    expect(sent).toEqual(["\x1b[<0;5;3M\x1b[<0;5;3m"]);
    expect(opened).toHaveLength(1);
  });
});
