// @vitest-environment jsdom
// PHUI-TERM - the icon-only control: a stable name, the same title, a long-press label drawn outside any clipping
// ancestor, and the caller's own handlers still running.

import { act, createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IconBtn } from "./IconBtn";
import { mount, type Mounted } from "./driveTestkit";

let m: Mounted | null = null;
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  m?.unmount();
  m = null;
  vi.useRealTimers();
});

const pointer = (el: Element, type: string, pointerType = "touch"): void =>
  act(() => {
    el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, pointerType, clientX: 10, clientY: 10 }));
  });

describe("IconBtn", () => {
  it("carries one name as aria-label AND title, a testid, and forwards its ref", () => {
    const ref = createRef<HTMLButtonElement>();
    m = mount(<IconBtn ref={ref} label="Read mode" testId="x" icon={<svg />} aria-pressed={false} />);
    const b = m.host.querySelector<HTMLButtonElement>('[data-testid="x"]')!;
    expect(b.getAttribute("aria-label")).toBe("Read mode");
    expect(b.getAttribute("title")).toBe("Read mode");
    expect(b.getAttribute("type")).toBe("button");
    expect(b.getAttribute("aria-pressed")).toBe("false");
    expect(ref.current).toBe(b);
  });

  it("a 500 ms touch press shows the label in <body> (never inside a clipping ancestor), a release lets it go", () => {
    m = mount(
      <div style={{ overflow: "hidden" }}>
        <IconBtn label="Hide panel" testId="x" icon={<svg />} />
      </div>,
    );
    const b = m.host.querySelector('[data-testid="x"]')!;
    pointer(b, "pointerdown");
    act(() => {
      vi.advanceTimersByTime(499);
    });
    expect(document.querySelector(".kb-longlabel")).toBeNull();
    act(() => {
      vi.advanceTimersByTime(2);
    });
    const label = document.querySelector(".kb-longlabel")!;
    expect(label.textContent).toBe("Hide panel");
    expect(label.parentElement).toBe(document.body);
    pointer(b, "pointerup");
    act(() => {
      vi.advanceTimersByTime(2000);
    });
    expect(document.querySelector(".kb-longlabel")).toBeNull();
  });

  it("a mouse never shows it, and the caller's own pointer handlers still run first-come", () => {
    const down = vi.fn();
    m = mount(<IconBtn label="More" testId="x" icon={<svg />} onPointerDown={down} />);
    const b = m.host.querySelector('[data-testid="x"]')!;
    pointer(b, "pointerdown", "mouse");
    act(() => {
      vi.advanceTimersByTime(900);
    });
    expect(down).toHaveBeenCalledTimes(1);
    expect(document.querySelector(".kb-longlabel")).toBeNull();
  });
  it("PHUIPOL2: inside element fullscreen the label is drawn in the fullscreen element, else in <body>", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => host });
    try {
      m = mount(<IconBtn label="Hide panel" testId="x" icon={<svg />} />);
      pointer(m.host.querySelector('[data-testid="x"]')!, "pointerdown");
      act(() => {
        vi.advanceTimersByTime(501);
      });
      expect(document.querySelector(".kb-longlabel")!.parentElement).toBe(host);
    } finally {
      delete (document as unknown as Record<string, unknown>).fullscreenElement;
      host.remove();
    }
  });
});
