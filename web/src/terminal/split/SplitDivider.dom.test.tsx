// @vitest-environment jsdom
// The divider: a drag moves the panes with the pointer and tells the grids once, at its end; the keys and a
// double click do the same.

import { useRef, useState, type ReactElement } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { onLayout } from "../layoutSignal";
import { KEYS_SETTLE_MS, SplitDivider } from "./SplitDivider";

let told: string[];
let stop: () => void;
let saved: number[];

function Panes({ start = 50 }: { start?: number }): ReactElement {
  const boxRef = useRef<HTMLDivElement | null>(null);
  const [share, setShare] = useState(start);
  return (
    <div
      ref={(el) => {
        boxRef.current = el;
        // 1008 px: the 8 px of the divider and 1000 for the two panes.
        if (el) el.getBoundingClientRect = () => ({ left: 0, right: 1008, top: 0, bottom: 500, width: 1008, height: 500, x: 0, y: 0, toJSON() {} });
      }}
      data-testid="box"
    >
      <SplitDivider
        boxRef={boxRef}
        share={share}
        minPane={300}
        controls="left"
        onShare={(n) => {
          saved.push(n);
          setShare(n);
        }}
      />
    </div>
  );
}
const divider = (): HTMLElement => screen.getByRole("separator");
const left = (): string => screen.getByTestId("box").style.getPropertyValue("--kb-split-l");

beforeEach(() => {
  vi.useFakeTimers();
  told = [];
  saved = [];
  stop = onLayout((cause) => told.push(cause));
});
afterEach(() => {
  stop();
  cleanup();
  vi.useRealTimers();
});

describe("SplitDivider", () => {
  it("a drag moves the panes at once, and is saved and told once, when it ends", () => {
    render(<Panes />);
    fireEvent.pointerDown(divider(), { button: 0, pointerId: 1, clientX: 504 });
    for (const x of [450, 420, 404]) fireEvent.pointerMove(divider(), { pointerId: 1, clientX: x });
    expect(left()).toBe("40fr");
    expect(saved).toEqual([]);
    expect(told).toEqual([]);
    fireEvent.pointerUp(divider(), { pointerId: 1 });
    fireEvent.lostPointerCapture(divider(), { pointerId: 1 });
    expect(saved).toEqual([40]);
    expect(told).toEqual(["panes"]);
  });

  it("a drag stops at the narrowest pane; a press that moves nothing tells nothing", () => {
    render(<Panes />);
    fireEvent.pointerDown(divider(), { button: 0, pointerId: 1, clientX: 504 });
    fireEvent.pointerUp(divider(), { pointerId: 1 });
    expect(told).toEqual([]);
    fireEvent.pointerDown(divider(), { button: 0, pointerId: 1, clientX: 504 });
    fireEvent.pointerMove(divider(), { pointerId: 1, clientX: 10 });
    fireEvent.pointerUp(divider(), { pointerId: 1 });
    expect(saved).toEqual([30]);
    // The pointer moving on without a press moves nothing.
    fireEvent.pointerMove(divider(), { pointerId: 1, clientX: 700 });
    expect(left()).toBe("30fr");
  });

  it("the arrow keys, Home and End move it; a run of keys is told once, when it is over", () => {
    render(<Panes />);
    expect(divider().tabIndex).toBe(0);
    expect(divider().getAttribute("aria-valuenow")).toBe("50");
    for (const key of ["ArrowRight", "ArrowRight", "ArrowLeft"]) fireEvent.keyDown(divider(), { key });
    expect(divider().getAttribute("aria-valuenow")).toBe("52");
    expect(left()).toBe("52fr");
    expect(told).toEqual([]);
    act(() => void vi.advanceTimersByTime(KEYS_SETTLE_MS));
    expect(told).toEqual(["panes"]);
    fireEvent.keyDown(divider(), { key: "End" });
    expect(left()).toBe("70fr");
    fireEvent.keyDown(divider(), { key: "Home" });
    expect(left()).toBe("30fr");
    // At the end of its way the key moves nothing more.
    act(() => void vi.advanceTimersByTime(KEYS_SETTLE_MS));
    told.length = 0;
    fireEvent.keyDown(divider(), { key: "ArrowLeft" });
    act(() => void vi.advanceTimersByTime(KEYS_SETTLE_MS));
    expect(told).toEqual([]);
  });

  it("a chord is not the divider's", () => {
    render(<Panes />);
    expect(fireEvent.keyDown(divider(), { key: "ArrowLeft", altKey: true })).toBe(true);
    expect(saved).toEqual([]);
  });

  it("a double click makes two halves, and tells it once", () => {
    render(<Panes start={62} />);
    fireEvent.doubleClick(divider());
    expect(left()).toBe("50fr");
    fireEvent.doubleClick(divider());
    expect(told).toEqual(["panes"]);
  });
});
