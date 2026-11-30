// @vitest-environment jsdom
// PHONEMIN: the phone needs strip starts under the measured header (the lowest bottom edge of the
// header's two rows) and falls back to nothing when there is no header or the layout is not a phone.
import { useRef } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { headerBottom, useNeedsTop } from "./useNeedsTop";

function rect(bottom: number, height = 40): DOMRect {
  return { x: 0, y: bottom - height, top: bottom - height, bottom, left: 0, right: 100, width: 100, height, toJSON: () => ({}) } as DOMRect;
}

function header(rows: Array<[string, number]>): void {
  const root = document.createElement("div");
  root.setAttribute("data-kb-term-root", "");
  for (const [cls, bottom] of rows) {
    const el = document.createElement("div");
    el.className = cls;
    el.getBoundingClientRect = () => rect(bottom);
    root.appendChild(el);
  }
  document.body.appendChild(root);
}

function Slot({ enabled }: { enabled: boolean }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useNeedsTop(ref, enabled);
  return <div ref={ref} data-testid="slot" />;
}

afterEach(() => {
  cleanup();
  document.body.innerHTML = "";
});

describe("useNeedsTop", () => {
  it("headerBottom is the lowest bottom edge of the bar and the extra row; null with no header", () => {
    expect(headerBottom(document)).toBeNull();
    header([
      ["kb-term-phone__bar", 52],
      ["kb-term-phone__extra", 101.2],
    ]);
    expect(headerBottom(document)).toBe(101.2);
  });

  it("writes --kb-needs-top (rounded up) on the slot while enabled", () => {
    header([
      ["kb-term-phone__bar", 52],
      ["kb-term-phone__extra", 101.2],
    ]);
    const { getByTestId } = render(<Slot enabled />);
    expect(getByTestId("slot").style.getPropertyValue("--kb-needs-top")).toBe("102px");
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
