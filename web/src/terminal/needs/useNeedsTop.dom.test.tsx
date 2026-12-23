// @vitest-environment jsdom
// PHONEMIN: the phone needs strip starts under the measured header (the lowest bottom edge of the
// header's two rows) and falls back to nothing when there is no header or the layout is not a phone.
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";
import { headerBottom, useNeedsTop } from "./useNeedsTop";

function rect(bottom: number, height = 40): DOMRect {
  return { x: 0, y: bottom - height, top: bottom - height, bottom, left: 0, right: 100, width: 100, height, toJSON: () => ({}) } as DOMRect;
}

function header(rows: Array<[string, number]>): HTMLElement {
  const root = document.createElement("div");
  root.setAttribute("data-kb-term-root", "");
  for (const [cls, bottom] of rows) {
    const el = document.createElement("div");
    el.className = cls;
    el.getBoundingClientRect = () => rect(bottom);
    root.appendChild(el);
  }
  document.body.appendChild(root);
  return root;
}

/** Animation frames held until `run()`, so a test sees exactly how many the hook asks for. */
function stubFrames() {
  let next = 1;
  const queue = new Map<number, FrameRequestCallback>();
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    queue.set(next, cb);
    return next++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void queue.delete(id));
  return {
    pending: () => queue.size,
    run: () => {
      const due = [...queue.values()];
      queue.clear();
      for (const cb of due) cb(0);
    },
  };
}

/** A ResizeObserver that only records: how many were built, and what the live one follows. */
function stubResizeObserver() {
  const seen = { built: 0, targets: new Set<Element>() };
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor() {
        seen.built += 1;
      }
      observe(t: Element): void {
        seen.targets.add(t);
      }
      unobserve(t: Element): void {
        seen.targets.delete(t);
      }
      disconnect(): void {
        seen.targets.clear();
      }
    },
  );
  return seen;
}

function Slot({ enabled }: { enabled: boolean }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useNeedsTop(ref, enabled);
  return <div ref={ref} data-testid="slot" />;
}

afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

describe("useNeedsTop", () => {
  it("headerBottom is the bottom edge of the bar; null with no header; a retired extra row is ignored", () => {
    expect(headerBottom(document)).toBeNull();
    header([
      ["kb-term-phone__bar", 52.2],
      ["kb-term-phone__extra", 101.2],
    ]);
    expect(headerBottom(document)).toBe(52.2);
  });

  it("writes --kb-needs-top (rounded up) on the slot while enabled", () => {
    header([["kb-term-phone__bar", 52.2]]);
    const { getByTestId } = render(<Slot enabled />);
    expect(getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("53px");
  });

  it("leaves the variable unset with no header, and never writes it when not a phone", () => {
    const { getByTestId, unmount } = render(<Slot enabled />);
    expect(getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("");
    unmount();
    header([["kb-term-phone__bar", 60]]);
    const off = render(<Slot enabled={false} />);
    expect(off.getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("");
  });

  it("removes the variable again when the phone layout ends", () => {
    header([["kb-term-phone__bar", 60]]);
    const { getByTestId, rerender } = render(<Slot enabled />);
    expect(getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("60px");
    rerender(<Slot enabled={false} />);
    expect(getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("");
  });
});

describe("useNeedsTop measuring loop", () => {
  const top = (slot: HTMLElement): string => slot.style.getPropertyValue("--kb-needs-top");

  it("a header that is already there is measured at once: no frame is asked for, one observer follows it", () => {
    const frames = stubFrames();
    const ro = stubResizeObserver();
    const root = header([["kb-term-phone__bar", 52]]);
    const { getByTestId } = render(<Slot enabled />);
    expect(top(getByTestId("slot"))).toBe("52px");
    expect(frames.pending()).toBe(0);
    expect(ro.built).toBe(1);
    expect([...ro.targets]).toEqual([root.firstElementChild]);
  });

  it("a header that mounts a few frames later ends the search at the frame that finds it", () => {
    const frames = stubFrames();
    const ro = stubResizeObserver();
    const { getByTestId } = render(<Slot enabled />);
    const slot = getByTestId("slot");
    for (let i = 0; i < 3; i += 1) {
      expect(frames.pending()).toBe(1);
      frames.run();
    }
    expect(top(slot)).toBe("");
    const root = header([["kb-term-phone__bar", 64]]);
    frames.run();
    expect(top(slot)).toBe("64px");
    expect(frames.pending()).toBe(0);
    expect(ro.built).toBe(1);
    expect([...ro.targets]).toEqual([root.firstElementChild]);
  });

  it("with no header the search gives up after its budget instead of running on", () => {
    const frames = stubFrames();
    render(<Slot enabled />);
    let ran = 0;
    while (frames.pending() > 0 && ran < 500) {
      frames.run();
      ran += 1;
    }
    expect(ran).toBe(90);
  });

  it("a header that appears after the search ended is still picked up, with no new frame", async () => {
    const frames = stubFrames();
    const ro = stubResizeObserver();
    const { getByTestId } = render(<Slot enabled />);
    while (frames.pending() > 0) frames.run();
    const root = header([["kb-term-phone__bar", 70]]);
    await waitFor(() => expect(top(getByTestId("slot"))).toBe("70px"));
    expect(frames.pending()).toBe(0);
    expect(ro.built).toBe(1);
    expect([...ro.targets]).toEqual([root.firstElementChild]);
  });

  it("a remounted header is followed by the same observer, re-pointed", async () => {
    stubFrames();
    const ro = stubResizeObserver();
    const first = header([["kb-term-phone__bar", 52]]);
    const { getByTestId } = render(<Slot enabled />);
    first.remove();
    const second = header([["kb-term-phone__bar", 88]]);
    await waitFor(() => expect(top(getByTestId("slot"))).toBe("88px"));
    expect(ro.built).toBe(1);
    expect([...ro.targets]).toEqual([second.firstElementChild]);
  });

  it("unmounting during the search cancels the frame it was waiting on", () => {
    const frames = stubFrames();
    const { unmount } = render(<Slot enabled />);
    expect(frames.pending()).toBe(1);
    unmount();
    expect(frames.pending()).toBe(0);
  });
});
