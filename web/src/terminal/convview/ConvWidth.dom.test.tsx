// @vitest-environment jsdom
// The width of the conversation, in the real view over a stand-in list. The layout is stubbed: a character is
// 10 px and the list has `listW` px, so the room is a tenth of that.

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { forwardRef, useImperativeHandle, type ReactElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const rewrapped = vi.fn();
let renders = 0;
let textKeys: Array<string | undefined> = [];
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(props: { edges?: ReactNode; textKey?: string }, ref): ReactElement {
    renders += 1;
    textKeys.push(props.textKey);
    useImperativeHandle(ref, () => ({ isAtEnd: () => true, rewrapped }));
    return (
      <div data-testid="convview-scroll" className="kb-convview__scroll">
        {props.edges}
      </div>
    );
  }),
}));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: undefined,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    total: 0,
    loadedFrom: undefined,
    loadOlder: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));

import { ConvView } from "./ConvView";
import { WIDTH_KEY, resetPrefsSnapshotForTests } from "./convViewPrefs";

let listW = 1800;
const observers = new Set<() => void>();
const protoRect = Element.prototype.getBoundingClientRect;

beforeEach(() => {
  localStorage.clear();
  resetPrefsSnapshotForTests();
  vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
  listW = 1800;
  renders = 0;
  textKeys = [];
  rewrapped.mockClear();
  observers.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      tell: () => void;
      constructor(cb: () => void) {
        this.tell = () => cb();
      }
      observe(el: Element): void {
        if (el.classList.contains("kb-convview__probe")) observers.add(this.tell);
      }
      unobserve(): void {}
      disconnect(): void {
        observers.delete(this.tell);
      }
    },
  );
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this.classList.contains("kb-convview__scroll") ? listW : 0;
    },
  });
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    return this.classList.contains("kb-convview__probe") ? ({ width: 1000, height: 0, left: 0, top: 0, right: 1000, bottom: 0 } as DOMRect) : protoRect.call(this);
  };
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientWidth;
  Element.prototype.getBoundingClientRect = protoRect;
});

const laidOut = (): void => act(() => observers.forEach((tell) => tell()));
const frame = (): void => act(() => void vi.advanceTimersByTime(20));
function open(phone = false): void {
  render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness="claude"
      termId="t1"
      termFontPx={14}
      {...(phone ? { phone: true } : { stripRows: 8, cellPx: 17, maxStripRows: 20, onStripRows: () => undefined })}
      onClose={() => undefined}
      height={600}
      onFocusTerm={() => undefined}
    />,
  );
  laidOut();
}
const col = (): string => screen.getByTestId("convview").style.getPropertyValue("--kbcv-col");
const right = (): HTMLElement => screen.getByTestId("convview-edge-right");
const left = (): HTMLElement => screen.getByTestId("convview-edge-left");
const stored = (): unknown => JSON.parse(localStorage.getItem(WIDTH_KEY) ?? "null");

describe("the edges of the conversation", () => {
  it("who never chose has the reading width; the edge says it as a separator", () => {
    open();
    expect(col()).toBe("100ch");
    expect(right().getAttribute("role")).toBe("separator");
    expect(right().tabIndex).toBe(0);
    expect(right().getAttribute("aria-valuenow")).toBe("100");
    expect(right().getAttribute("aria-valuemax")).toBe("180");
    expect(right().getAttribute("aria-valuetext")).toBe("100 characters per line");
  });

  it("a drag writes the width once a frame, tells the list, renders nothing, and is stored once at its end", () => {
    open();
    const set = vi.spyOn(Storage.prototype, "setItem");
    fireEvent.pointerDown(right(), { button: 0, pointerId: 1, clientX: 1000 });
    const before = renders;
    for (const x of [1010, 1050, 1100]) fireEvent.pointerMove(right(), { pointerId: 1, clientX: x });
    expect(col()).toBe("100ch");
    frame();
    // 100 px of the pointer are 20 characters: the other edge moves as far.
    expect(col()).toBe("120ch");
    expect(rewrapped).toHaveBeenCalledTimes(1);
    fireEvent.pointerMove(right(), { pointerId: 1, clientX: 1150 });
    frame();
    expect(col()).toBe("130ch");
    expect(renders).toBe(before);
    expect(set).not.toHaveBeenCalled();
    fireEvent.pointerUp(right(), { pointerId: 1 });
    fireEvent.lostPointerCapture(right(), { pointerId: 1 });
    expect(set.mock.calls.filter(([k]) => k === WIDTH_KEY)).toHaveLength(1);
    set.mockRestore();
    expect(stored()).toEqual({ ch: 130, full: false });
    expect(col()).toBe("130ch");
  });

  it("the last move counts also without a frame; the left edge goes the other way", () => {
    open();
    fireEvent.pointerDown(left(), { button: 0, pointerId: 1, clientX: 400 });
    fireEvent.pointerMove(left(), { pointerId: 1, clientX: 300 });
    fireEvent.pointerUp(left(), { pointerId: 1 });
    expect(stored()).toEqual({ ch: 120, full: false });
  });

  it("dragged to the end of the room it is full, stored as that; a double click gives the reading width back", () => {
    open();
    fireEvent.pointerDown(right(), { button: 0, pointerId: 1, clientX: 1000 });
    fireEvent.pointerMove(right(), { pointerId: 1, clientX: 1395 });
    fireEvent.pointerUp(right(), { pointerId: 1 });
    expect(stored()).toEqual({ ch: 100, full: true });
    expect(col()).toBe("100cqi");
    expect(right().getAttribute("aria-valuetext")).toBe("Full width");
    fireEvent.doubleClick(left());
    expect(stored()).toBeNull();
    expect(col()).toBe("100ch");
  });

  it("the keys set it, and the list is told that the text wraps again", () => {
    open();
    const was = textKeys.at(-1);
    fireEvent.keyDown(right(), { key: "ArrowRight" });
    expect(stored()).toEqual({ ch: 104, full: false });
    expect(textKeys.at(-1)).not.toBe(was);
    fireEvent.keyDown(right(), { key: "Home" });
    expect(col()).toBe("60ch");
    fireEvent.keyDown(right(), { key: "End" });
    expect(col()).toBe("100cqi");
  });

  it("a width with more characters than the room is kept, and the edge says what shows", () => {
    localStorage.setItem(WIDTH_KEY, JSON.stringify({ ch: 150, full: false }));
    listW = 1200;
    open();
    expect(right().getAttribute("aria-valuenow")).toBe("120");
    fireEvent.pointerDown(right(), { button: 0, pointerId: 1, clientX: 1000 });
    // A hand that shakes on a press is not a drag.
    fireEvent.pointerMove(right(), { pointerId: 1, clientX: 1002 });
    fireEvent.pointerUp(right(), { pointerId: 1 });
    expect(stored()).toEqual({ ch: 150, full: false });
    // The text fills this room: the button gives the reading width.
    expect(screen.getByTestId("convview-width").getAttribute("aria-label")).toBe("Reading width");
    fireEvent.click(screen.getByTestId("convview-width"));
    expect(col()).toBe("100ch");
  });

  it("without room for a choice there are no edges and no button; with room they come", () => {
    listW = 620;
    open();
    expect(screen.queryByTestId("convview-edge-right")).toBeNull();
    expect(screen.queryByTestId("convview-edge-left")).toBeNull();
    expect(screen.queryByTestId("convview-width")).toBeNull();
    listW = 1800;
    laidOut();
    expect(right()).toBeTruthy();
    expect(screen.getByTestId("convview-width")).toBeTruthy();
  });

  it("the phone has neither, and keeps its own width", () => {
    localStorage.setItem(WIDTH_KEY, JSON.stringify({ ch: 60, full: false }));
    open(true);
    expect(screen.queryByTestId("convview-edge-right")).toBeNull();
    expect(screen.queryByTestId("convview-width")).toBeNull();
    expect(col()).toBe("");
  });
});

describe("the button in the bar", () => {
  it("goes between the full width and the width that was chosen", () => {
    localStorage.setItem(WIDTH_KEY, JSON.stringify({ ch: 80, full: false }));
    open();
    const button = (): HTMLElement => screen.getByTestId("convview-width");
    expect(button().getAttribute("aria-label")).toBe("Full width");
    fireEvent.click(button());
    expect(col()).toBe("100cqi");
    expect(button().getAttribute("aria-label")).toBe("Reading width");
    fireEvent.click(button());
    expect(col()).toBe("80ch");
  });
});
