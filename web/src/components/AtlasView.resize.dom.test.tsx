// @vitest-environment jsdom
// The atlas canvas repaints when its box changes size: once per frame however
// many size reports land in it, not at all when nothing changed, and never after
// the view is gone.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import AtlasView from "./AtlasView";
import ConfirmProvider from "./ConfirmProvider";
import type { DocSummary } from "../api/client";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));

const DOC: DocSummary = {
  id: "a",
  title: "Doc a",
  path: "a.html",
  folder: "",
  source_relative: "a.html",
  word_count: 1,
  mtime_unix: 1,
};
const DOCS = [DOC];

/** The canvas's box in CSS px. */
let box = { w: 0, h: 0 };
const clearRect = vi.fn();
/** A 2d context on which every call but `clearRect` does nothing. */
const context = new Proxy<Record<string, unknown>>(
  { clearRect },
  { get: (t, k) => t[k as string] ?? (() => undefined), set: () => true },
);

class FakeRO {
  static all: FakeRO[] = [];
  observed: Element[] = [];
  disconnected = false;
  constructor(readonly cb: () => void) {
    FakeRO.all.push(this);
  }
  observe(el: Element): void {
    this.observed.push(el);
  }
  unobserve(): void {}
  disconnect(): void {
    this.disconnected = true;
  }
}

const frames = new Map<number, FrameRequestCallback>();
let nextFrame = 0;
function runFrame(): void {
  const due = [...frames.values()];
  frames.clear();
  act(() => due.forEach((cb) => cb(0)));
}

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={qc}>
      <ConfirmProvider>
        <MemoryRouter>
          <AtlasView docs={DOCS} kb="canon" />
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>,
  );
  const canvas = view.container.querySelector<HTMLCanvasElement>("canvas.atlas__canvas")!;
  const observer = FakeRO.all.find((o) => o.observed.includes(canvas))!;
  return { ...view, canvas, observer };
}

beforeEach(() => {
  box = { w: 600, h: 360 };
  Object.defineProperty(HTMLCanvasElement.prototype, "clientWidth", { configurable: true, get: () => box.w });
  Object.defineProperty(HTMLCanvasElement.prototype, "clientHeight", { configurable: true, get: () => box.h });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as never);
  vi.stubGlobal("devicePixelRatio", 2);
  vi.stubGlobal("ResizeObserver", FakeRO);
  // No answer from a daemon: nothing but the canvas's size changes in these tests.
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++nextFrame, cb);
    return nextFrame;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(HTMLCanvasElement.prototype, "clientWidth");
  Reflect.deleteProperty(HTMLCanvasElement.prototype, "clientHeight");
  FakeRO.all = [];
  frames.clear();
});

describe("the atlas canvas and its size", () => {
  it("repaints once per frame at the new size and pixel ratio", () => {
    const { canvas, observer } = mount();
    expect([canvas.width, canvas.height]).toEqual([1200, 720]);
    const painted = clearRect.mock.calls.length;
    expect(painted).toBeGreaterThan(0);

    box = { w: 900, h: 540 };
    observer.cb();
    observer.cb();
    observer.cb();
    expect(frames.size).toBe(1);
    expect(clearRect.mock.calls.length).toBe(painted);
    runFrame();
    expect(clearRect.mock.calls.length).toBe(painted + 1);
    expect([canvas.width, canvas.height]).toEqual([1800, 1080]);

    // The next change is a new frame and a new paint.
    box = { w: 450, h: 270 };
    observer.cb();
    runFrame();
    expect(clearRect.mock.calls.length).toBe(painted + 2);
    expect([canvas.width, canvas.height]).toEqual([900, 540]);
  });

  it("does not repaint for a report that changes nothing, like the one made on observe", () => {
    const { observer } = mount();
    const painted = clearRect.mock.calls.length;
    observer.cb();
    runFrame();
    expect(clearRect.mock.calls.length).toBe(painted);
  });

  it("stops observing on unmount and drops the frame it had asked for", () => {
    const { observer, unmount } = mount();
    box = { w: 900, h: 540 };
    observer.cb();
    expect(frames.size).toBe(1);
    const painted = clearRect.mock.calls.length;
    unmount();
    expect(observer.disconnected).toBe(true);
    expect(frames.size).toBe(0);
    expect(clearRect.mock.calls.length).toBe(painted);
  });
});
