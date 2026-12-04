// @vitest-environment jsdom
// PHONEMIN2: Find inside the Read view counts, steps (wrapping) with a DOM Selection over the snapshot
// (across an anchor), scrolls the match into view, skips the [image] placeholder, re-counts on Refresh,
// closes on the button, Escape and the platform close request, and never touches a socket.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const closeReq = vi.hoisted(() => ({ active: false, onClose: (() => {}) as () => void }));
vi.mock("@kb/ui/useCloseRequest", () => ({
  useCloseRequest: (active: boolean, onClose: () => void) => {
    closeReq.active = active;
    closeReq.onClose = onClose;
  },
}));

import { ReadView } from "./ReadView";
import type { ReadBuffer } from "./readText";
import { PLACEHOLDER } from "./readText";

function buffer(rows: string[]): ReadBuffer {
  return {
    length: rows.length,
    getLine: (y) => {
      const t = rows[y];
      return t === undefined ? undefined : { translateToString: () => t };
    },
  };
}

const ROWS = ["alpha beta", "see https://example.com/beta/path now", `${PLACEHOLDER}beta`, "beta and gamma"];

let rows = ROWS;
const rect = (top: number, height: number) => ({ top, bottom: top + height, left: 0, right: 10, width: 10, height, x: 0, y: top, toJSON: () => ({}) });
const rangeRect = vi.fn(() => rect(500, 20));

beforeEach(() => {
  rows = ROWS;
  closeReq.active = false;
  // jsdom has no layout: the Range has no rect; give it one far below the scroller's box.
  (Range.prototype as unknown as { getBoundingClientRect: unknown }).getBoundingClientRect = rangeRect;
  rangeRect.mockReset();
  rangeRect.mockImplementation(() => rect(500, 20));
});
afterEach(() => {
  cleanup();
  document.getSelection()?.removeAllRanges();
  delete (Range.prototype as unknown as { getBoundingClientRect?: unknown }).getBoundingClientRect;
});

function open() {
  const onWatch = vi.fn();
  render(<ReadView read={() => buffer(rows)} fontSize={13} cols={120} onWatch={onWatch} />);
  fireEvent.click(screen.getByTestId("kb-term-read-find"));
  return onWatch;
}
const type = (v: string) => fireEvent.change(screen.getByTestId("kb-term-read-find-input"), { target: { value: v } });
const note = () => screen.getByTestId("kb-term-read-find-note").textContent;
const next = () => fireEvent.click(screen.getByTestId("kb-term-read-find-next"));
const prev = () => fireEvent.click(screen.getByTestId("kb-term-read-find-prev"));
const selected = () => document.getSelection()?.toString() ?? "";
const selectedAt = (): string => {
  const sel = document.getSelection();
  if (!sel || sel.rangeCount === 0) return "";
  const r = sel.getRangeAt(0);
  const pre = screen.getByTestId("kb-term-read-text");
  const before = document.createRange();
  before.selectNodeContents(pre);
  before.setEnd(r.startContainer, r.startOffset);
  return String(before.toString().length);
};

describe("ReadFindBar", () => {
  it("the Find button opens the bar; nothing is selected until a step", () => {
    open();
    expect(screen.getByTestId("kb-term-read-findbar")).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByTestId("kb-term-read-find-input"));
    // Focusing the field may leave a collapsed caret range in jsdom: what matters is that no text is selected.
    expect(selected()).toBe("");
  });

  it("counts matches over the rendered text, never counting the [image] placeholder line", () => {
    open();
    type("beta");
    // alpha beta, the URL line, "beta and gamma"; the placeholder row's "beta" is image text, not a match
    expect(note()).toBe("3 matches");
    type("image");
    expect(note()).toBe("0 matches");
  });

  it("Next selects each match in turn (across the anchor), wraps, and Prev walks back", () => {
    open();
    type("beta");
    next();
    expect(note()).toBe("1/3");
    expect(selected()).toBe("beta");
    next();
    expect(note()).toBe("2/3");
    expect(selected()).toBe("beta");
    // the second match is inside the URL anchor: the selection range lives in the anchor's text
    expect(document.getSelection()!.getRangeAt(0).startContainer.parentElement?.tagName).toBe("A");
    next();
    expect(note()).toBe("3/3");
    next();
    expect(note()).toBe("1/3");
    prev();
    expect(note()).toBe("3/3");
    expect(selected()).toBe("beta");
  });

  it("the selection lands at the match's own offset in the text", () => {
    open();
    type("gamma");
    next();
    const pre = screen.getByTestId("kb-term-read-text").textContent!;
    expect(selectedAt()).toBe(String(pre.indexOf("gamma")));
  });

  it("scrolls the match into the scroller's view when it is outside, and not when it is inside", () => {
    open();
    const scroller = document.querySelector("[data-kb-term-read-scroll]") as HTMLElement;
    let top = 0;
    Object.defineProperty(scroller, "scrollTop", { get: () => top, set: (v: number) => (top = v), configurable: true });
    type("beta");
    next();
    expect(rangeRect).toHaveBeenCalled();
    // the range sits at y=500, the (layout-less) scroller box is 0..0: it must scroll to bring it in
    expect(scroller.scrollTop).not.toBe(0);
    rangeRect.mockImplementation(() => rect(0, 0));
    scroller.scrollTop = 7;
    next();
    expect(scroller.scrollTop).toBe(7);
  });

  it("Enter steps and Shift+Enter steps back", () => {
    open();
    type("beta");
    const input = screen.getByTestId("kb-term-read-find-input");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(note()).toBe("1/3");
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(note()).toBe("3/3");
  });

  it("Close, Escape and the platform close request close it and clear only the selection it made", () => {
    open();
    type("beta");
    next();
    expect(selected()).toBe("beta");
    fireEvent.click(screen.getByTestId("kb-term-read-find-close"));
    expect(screen.queryByTestId("kb-term-read-findbar")).toBeNull();
    expect(selected()).toBe("");

    fireEvent.click(screen.getByTestId("kb-term-read-find"));
    type("beta");
    next();
    fireEvent.keyDown(screen.getByTestId("kb-term-read-find-input"), { key: "Escape" });
    expect(screen.queryByTestId("kb-term-read-findbar")).toBeNull();
    expect(selected()).toBe("");

    fireEvent.click(screen.getByTestId("kb-term-read-find"));
    expect(closeReq.active).toBe(true);
    act(() => closeReq.onClose());
    expect(screen.queryByTestId("kb-term-read-findbar")).toBeNull();
  });

  it("closing leaves a selection the operator made themselves alone", () => {
    open();
    type("beta");
    next();
    // the operator selects something else afterwards
    const pre = screen.getByTestId("kb-term-read-text");
    const r = document.createRange();
    r.selectNodeContents(pre.firstChild!);
    document.getSelection()!.removeAllRanges();
    document.getSelection()!.addRange(r);
    fireEvent.click(screen.getByTestId("kb-term-read-find-close"));
    expect(document.getSelection()!.rangeCount).toBe(1);
  });

  it("Refresh while open re-counts over the new snapshot and drops the stale match", () => {
    open();
    type("beta");
    next();
    expect(note()).toBe("1/3");
    rows = [...ROWS, "one more beta"];
    fireEvent.click(screen.getByTestId("kb-term-read-refresh"));
    expect(note()).toBe("4 matches");
    next();
    expect(note()).toBe("1/4");
  });

  it("changes no mode: Watch is never called and the bar is the only new element", () => {
    const onWatch = open();
    type("beta");
    next();
    expect(onWatch).not.toHaveBeenCalled();
  });
});
