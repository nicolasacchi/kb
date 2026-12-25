// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cursorAt, holdInPlace, showCursor, type ShownCursor } from "./diffLanding";

function cursor(over: Partial<ShownCursor> = {}): ShownCursor {
  return { at: cursorAt("unified", "a.rs", 0), part: "hunk", acts: 0, ...over };
}

describe("showCursor", () => {
  it("leaves the page alone while nobody has moved the cursor", () => {
    const opened = showCursor(null, cursor({ part: "head" }), false);
    expect(opened.scroll).toBe(false);
    expect(showCursor(opened.shown, cursor(), true).scroll).toBe(false);
    // The reading order arrived and another file is first now.
    const first = cursor({ at: cursorAt("unified", "b.rs", 0) });
    expect(showCursor(opened.shown, first, false).scroll).toBe(false);
  });

  it("does not scroll back to an unmoved cursor when another file loads", () => {
    const shown = cursor({ at: cursorAt("unified", "c.rs", 1) });
    expect(showCursor(shown, { ...shown, acts: 4 }, true).scroll).toBe(false);
  });

  it("scrolls when the cursor moved", () => {
    const moved = cursor({ at: cursorAt("unified", "b.rs", 0) });
    expect(showCursor(cursor(), moved, true)).toEqual({ scroll: true, shown: moved });
    expect(showCursor(null, moved, true).scroll).toBe(true);
  });

  it("follows from a file's head to its hunk only while the reader has not acted", () => {
    const head = cursor({ part: "head", acts: 2 });
    const hunk: ShownCursor = { ...head, part: "hunk" };
    expect(showCursor(head, hunk, true).scroll).toBe(true);
    const late = showCursor(head, { ...hunk, acts: 3 }, true);
    expect(late.scroll).toBe(false);
    // The chance is spent: a later load does not scroll either.
    expect(showCursor(late.shown, { ...hunk, acts: 3 }, true).scroll).toBe(false);
  });
});

describe("holdInPlace", () => {
  let resized: () => void = () => undefined;
  let scroller: HTMLElement;
  let content: HTMLElement;
  let target: HTMLElement;
  // The page: `above` px of content over the target, `total` px in all.
  let above = 0;
  let total = 0;

  beforeEach(() => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(cb: () => void) {
          resized = cb;
        }
        observe() {}
        disconnect() {
          resized = () => undefined;
        }
      },
    );
    scroller = document.createElement("div");
    content = document.createElement("div");
    target = document.createElement("div");
    above = 1000;
    total = 5000;
    Object.defineProperty(scroller, "scrollHeight", { get: () => total });
    scroller.getBoundingClientRect = () => ({ top: 0 }) as DOMRect;
    target.getBoundingClientRect = () => ({ top: above - scroller.scrollTop }) as DOMRect;
    scroller.scrollTop = 800;
  });
  afterEach(() => vi.unstubAllGlobals());

  function grow(px: number) {
    above += px;
    total += px;
    resized();
  }

  it("keeps the element where it was while files above it load", () => {
    holdInPlace(() => target, scroller, content);
    grow(600);
    expect(scroller.scrollTop).toBe(1400);
    grow(-100);
    expect(scroller.scrollTop).toBe(1300);
  });

  it("lets go as soon as the reader acts", () => {
    holdInPlace(() => target, scroller, content);
    window.dispatchEvent(new Event("wheel"));
    grow(600);
    expect(scroller.scrollTop).toBe(800);
  });

  it("lets go when something else scrolls the page", () => {
    holdInPlace(() => target, scroller, content);
    scroller.scrollTop = 200;
    scroller.dispatchEvent(new Event("scroll"));
    grow(600);
    expect(scroller.scrollTop).toBe(200);
  });
});
