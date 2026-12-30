// @vitest-environment jsdom
// "Hide bar": when the hidden bar comes over the text and when it goes, and where the setting is kept.
import { act, cleanup, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BAR_HIDE_MS, BAR_HIDE_OUT_MS, HIDE_BAR_KEY, barHint, getHideBar, resetHideBarForTest, setHideBar, takeBarHint, useBarPeek, useHideBar } from "./barHide";
import { __resetPageFullscreen, togglePageFullscreen } from "./pageFullscreen";

beforeEach(() => {
  vi.useFakeTimers();
  window.localStorage.clear();
  resetHideBarForTest();
});
afterEach(() => {
  cleanup();
  __resetPageFullscreen();
  vi.useRealTimers();
});

function Page({ on = true, find = false, menu = false }: { on?: boolean; find?: boolean; menu?: boolean }) {
  const bar = useRef<HTMLDivElement | null>(null);
  const edge = useRef<HTMLDivElement | null>(null);
  const shown = useBarPeek(bar, edge, on, find);
  return (
    <>
      <div id="bar" ref={bar} data-shown={String(shown)}>
        <button id="b1">One</button>
        <button id="more" aria-haspopup="menu" aria-expanded={menu}>
          More
        </button>
      </div>
      <div id="edge" ref={edge} />
      <textarea id="pane" />
    </>
  );
}
const el = (id: string): HTMLElement => document.getElementById(id)!;
const shown = (): boolean => el("bar").dataset.shown === "true";
/** The pointer comes onto the element, with these buttons down. */
const over = (id: string, buttons = 0): void => act(() => void el(id).dispatchEvent(new MouseEvent("pointerover", { bubbles: true, buttons })));
const pass = (ms: number): void => act(() => void vi.advanceTimersByTime(ms));

describe("when a hidden bar shows", () => {
  it("is away at first; the pointer at the top edge brings it, and it stays while the pointer is in it", () => {
    render(<Page />);
    expect(shown()).toBe(false);
    over("pane");
    expect(shown()).toBe(false);
    over("edge");
    expect(shown()).toBe(true);
    over("b1");
    pass(5000);
    expect(shown()).toBe(true);
  });

  it("goes a moment after the pointer has left it, and not when the pointer is back by then", () => {
    render(<Page />);
    over("edge");
    over("pane");
    pass(BAR_HIDE_MS - 1);
    expect(shown()).toBe(true);
    over("b1");
    pass(BAR_HIDE_MS * 2);
    expect(shown()).toBe(true);
    over("pane");
    pass(BAR_HIDE_MS);
    expect(shown()).toBe(false);
  });

  it("a pointer that left the window over the edge has longer to come back", () => {
    render(<Page />);
    over("edge");
    act(() => void el("edge").dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: null })));
    pass(BAR_HIDE_OUT_MS - 1);
    expect(shown()).toBe(true);
    pass(1);
    expect(shown()).toBe(false);
  });

  it("a selection dragged up to the edge does not bring it, not even once the button is let go there; coming again does", () => {
    render(<Page />);
    over("pane", 1);
    over("edge", 1);
    expect(shown()).toBe(false);
    over("edge", 0);
    expect(shown()).toBe(false);
    over("pane", 0);
    over("edge", 0);
    expect(shown()).toBe(true);
  });

  it("a selection dragged onto a bar that is about to go does not keep it; a drag that began in the bar does", () => {
    render(<Page />);
    over("edge");
    over("pane");
    over("pane", 1);
    over("b1", 1);
    pass(BAR_HIDE_MS);
    expect(shown()).toBe(false);
    over("pane");
    over("edge");
    over("b1");
    over("more", 1);
    pass(5000);
    expect(shown()).toBe(true);
  });

  it("the keyboard in it brings it and keeps it, from one control to the next; it goes after the keyboard has left", () => {
    render(<Page />);
    act(() => el("b1").focus());
    expect(shown()).toBe(true);
    act(() => el("more").focus());
    pass(5000);
    expect(shown()).toBe(true);
    act(() => el("pane").focus());
    expect(shown()).toBe(true);
    pass(BAR_HIDE_MS);
    expect(shown()).toBe(false);
  });

  it("an open Find keeps it, and so does an open menu, wherever the pointer and the keyboard are", async () => {
    const { rerender } = render(<Page find />);
    expect(shown()).toBe(true);
    pass(5000);
    expect(shown()).toBe(true);
    rerender(<Page />);
    pass(BAR_HIDE_MS);
    expect(shown()).toBe(false);
    // A menu is found by the attribute its trigger wears: the observer answers in a microtask.
    rerender(<Page menu />);
    await act(async () => {});
    expect(shown()).toBe(true);
    pass(5000);
    expect(shown()).toBe(true);
    rerender(<Page />);
    await act(async () => {});
    pass(BAR_HIDE_MS);
    expect(shown()).toBe(false);
  });

  it("starts shown when the keyboard is in the bar, and says nothing while the bar is not hidden", () => {
    const { rerender } = render(<Page on={false} />);
    act(() => el("b1").focus());
    expect(shown()).toBe(false);
    rerender(<Page />);
    expect(shown()).toBe(true);
    rerender(<Page on={false} />);
    expect(shown()).toBe(false);
  });
});

describe("the setting", () => {
  const Reads = () => <i id="says">{String(useHideBar())}</i>;

  it("is off at first, live, and remembered in this browser", () => {
    render(<Reads />);
    expect(el("says").textContent).toBe("false");
    act(() => setHideBar(true));
    expect(el("says").textContent).toBe("true");
    expect(window.localStorage.getItem(HIDE_BAR_KEY)).toBe("1");
    // A new page reads it back.
    resetHideBarForTest();
    expect(getHideBar()).toBe(true);
    act(() => setHideBar(false));
    expect(window.localStorage.getItem(HIDE_BAR_KEY)).toBeNull();
  });

  it("another window's change is not followed: it would change this one's grid", () => {
    render(<Reads />);
    act(() => {
      window.localStorage.setItem(HIDE_BAR_KEY, "1");
      window.dispatchEvent(new StorageEvent("storage", { key: HIDE_BAR_KEY, newValue: "1" }));
    });
    expect(el("says").textContent).toBe("false");
    expect(getHideBar()).toBe(false);
  });

  it("the hint is due once for each time full screen begins, and again when the bar is hidden anew", () => {
    expect(takeBarHint()).toBe(true);
    expect(takeBarHint()).toBe(false);
    act(() => togglePageFullscreen(false));
    act(() => togglePageFullscreen(false));
    expect(takeBarHint()).toBe(true);
    setHideBar(true);
    expect(takeBarHint()).toBe(true);
  });

  it("the hint says how to get the bar and how to leave, with the key only where there is one", () => {
    expect(barHint("Shift+F11")).toBe("The bar is hidden. Move the pointer to the top edge or press F6 to see it. Shift+F11 leaves full screen.");
    expect(barHint(undefined)).not.toContain("F11");
    expect(barHint(undefined)).toContain("Exit");
  });
});
