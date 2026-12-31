// @vitest-environment jsdom
//
// The page's full screen with its hooks: who may hold it, who ends it, and the key.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { useState } from "react";
import {
  FramedContext,
  __resetPageFullscreen,
  exitPageFullscreen,
  isFullscreenKey,
  isWholeFullscreenKey,
  onPageFullscreen,
  pageFullscreen,
  togglePageFullscreen,
  toggleWholeFullscreen,
  useFullscreenKey,
  usePageFullscreenOwner,
} from "./pageFullscreen";
import { PaneContext, paneRole } from "./split/paneContext";
import { useFullscreen, type UseFullscreen } from "./useFullscreen";

let shown: Element | null = null;
const show = (el: Element | null): void => {
  shown = el;
  document.dispatchEvent(new Event("fullscreenchange"));
};
const root = document.documentElement as unknown as Record<string, unknown>;
/** The answer comes later than the call, as a browser's does. */
const grantIt = async (): Promise<void> => {
  await Promise.resolve();
  show(document.documentElement);
};
const request = vi.fn(grantIt);
/** A browser with full screen of its own (jsdom has none). */
function browser(): void {
  root.requestFullscreen = request;
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: async () => show(null) });
  Object.defineProperty(navigator, "keyboard", { configurable: true, value: { lock: async () => {}, unlock: () => {} } });
}

beforeEach(() => {
  shown = null;
  request.mockClear();
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => shown });
});
afterEach(() => {
  cleanup();
  __resetPageFullscreen();
  delete root.requestFullscreen;
  for (const k of ["fullscreenElement", "exitFullscreen"]) Reflect.deleteProperty(document, k);
  Reflect.deleteProperty(navigator, "keyboard");
});

describe("the store", () => {
  it("the browser is asked for the whole page, once for two presses, and its own exit ends the cover", async () => {
    browser();
    await act(async () => {
      togglePageFullscreen(false);
      togglePageFullscreen(false);
    });
    expect(request).toHaveBeenCalledTimes(1);
    expect(request.mock.contexts[0]).toBe(document.documentElement);
    expect(pageFullscreen()).toMatchObject({ on: true, native: true, entering: false });
    act(() => show(null));
    expect(pageFullscreen().on).toBe(false);
  });

  it("refused: the cover on the desktop, nothing on the phone; every change is told", async () => {
    browser();
    request.mockRejectedValue(new Error("denied"));
    const heard = vi.fn();
    const stop = onPageFullscreen(heard);
    await act(async () => togglePageFullscreen(false));
    expect(pageFullscreen()).toMatchObject({ on: true, native: false });
    expect(heard).toHaveBeenCalled();
    act(() => exitPageFullscreen());
    await act(async () => togglePageFullscreen(true));
    expect(pageFullscreen().on).toBe(false);
    stop();
    request.mockImplementation(grantIt);
  });
});

describe("the route owns it", () => {
  function Route({ shows, phone = false }: { shows: boolean; phone?: boolean }) {
    usePageFullscreenOwner(shows, phone);
    return null;
  }

  it("a render of the page keeps it; nothing to show, and leaving the page, end it", async () => {
    const r = render(<Route shows />);
    await act(async () => togglePageFullscreen(false));
    r.rerender(<Route shows />);
    expect(pageFullscreen().on).toBe(true);
    r.rerender(<Route shows={false} />);
    expect(pageFullscreen().on).toBe(false);
    r.rerender(<Route shows />);
    await act(async () => togglePageFullscreen(false));
    expect(pageFullscreen().on).toBe(true);
    r.unmount();
    expect(pageFullscreen().on).toBe(false);
  });

  it("a window narrowed into the phone layout: the cover ends, the browser's own stays", async () => {
    const r = render(<Route shows />);
    await act(async () => togglePageFullscreen(false));
    r.rerender(<Route shows phone />);
    expect(pageFullscreen().on).toBe(false);
    browser();
    r.rerender(<Route shows />);
    await act(async () => togglePageFullscreen(false));
    r.rerender(<Route shows phone />);
    expect(pageFullscreen()).toMatchObject({ on: true, native: true });
  });

  it("the whole page ends with the route, and when the route has nothing to show", async () => {
    browser();
    const r = render(<Route shows />);
    await act(async () => toggleWholeFullscreen());
    r.rerender(<Route shows phone />);
    expect(pageFullscreen()).toMatchObject({ on: false, whole: true });
    await act(async () => r.rerender(<Route shows={false} />));
    expect(pageFullscreen().whole).toBe(false);
    r.rerender(<Route shows />);
    await act(async () => toggleWholeFullscreen());
    expect(pageFullscreen().whole).toBe(true);
    await act(async () => r.unmount());
    expect(pageFullscreen()).toMatchObject({ whole: false, native: false });
  });
});

describe("what a panel sees", () => {
  let seen: Record<string, UseFullscreen> = {};
  function Panel({ id }: { id: string }) {
    const [el, setEl] = useState<HTMLElement | null>(null);
    seen[id] = useFullscreen(el, false);
    return <div id={id} ref={setEl} />;
  }
  beforeEach(() => void (seen = {}));

  it("on the terminal page: the active one is full screen, the other one is covered, and one that goes ends nothing", async () => {
    const page = (active: string, ids = ["a", "b"]) => (
      <FramedContext.Provider value={true}>
        {ids.map((id) => (
          <PaneContext.Provider key={id} value={paneRole(active === id, ids.length === 1)}>
            <Panel id={id} />
          </PaneContext.Provider>
        ))}
      </FramedContext.Provider>
    );
    const r = render(page("a"));
    await act(async () => seen.a.toggle());
    expect(seen.a).toMatchObject({ on: true, settled: true, covered: false, ownCover: false, keys: "Shift+F11" });
    expect(seen.b).toMatchObject({ on: false, pageOn: true, covered: true });
    r.rerender(page("b"));
    expect(seen.a).toMatchObject({ on: false, covered: true });
    expect(seen.b).toMatchObject({ on: true, covered: false });
    r.rerender(page("b", ["b"]));
    expect(pageFullscreen().on).toBe(true);
    act(() => seen.b.exit());
    expect(pageFullscreen().on).toBe(false);
  });

  it("the whole page: no panel is full screen in it, and one can come over it and give it back", async () => {
    browser();
    render(
      <FramedContext.Provider value={true}>
        <Panel id="a" />
      </FramedContext.Provider>,
    );
    expect(seen.a.whole).toMatchObject({ on: false, keys: "Ctrl+Shift+F11" });
    await act(async () => seen.a.whole!.toggle());
    expect(seen.a).toMatchObject({ on: false, pageOn: false, covered: false, whole: { on: true } });
    await act(async () => seen.a.toggle());
    expect(seen.a).toMatchObject({ on: true, settled: true, whole: { on: false } });
    act(() => seen.a.exit());
    expect(seen.a).toMatchObject({ on: false, whole: { on: true } });
    await act(async () => seen.a.whole!.toggle());
    expect(pageFullscreen()).toMatchObject({ on: false, whole: false, native: false });
  });

  it("the whole page is offered on the terminal page only, and only by a browser that can hold Escape", () => {
    const framed = (
      <FramedContext.Provider value={true}>
        <Panel id="a" />
      </FramedContext.Provider>
    );
    render(framed);
    expect(seen.a.whole).toBeNull();
    cleanup();
    __resetPageFullscreen();
    browser();
    render(<Panel id="a" />);
    expect(seen.a.whole).toBeNull();
    render(framed);
    expect(seen.a.whole).not.toBeNull();
  });

  it("the box is said to be final only once the browser has answered", async () => {
    browser();
    let grant = (): void => undefined;
    request.mockImplementationOnce(async () => {
      await new Promise<void>((r) => (grant = r));
      show(document.documentElement);
    });
    render(<Panel id="a" />);
    await act(async () => seen.a.toggle());
    expect(seen.a).toMatchObject({ on: true, settled: false });
    await act(async () => grant());
    expect(seen.a).toMatchObject({ on: true, settled: true });
  });

  it("on another page: it is its own cover, takes the page behind it out of reach, and ends with the panel", async () => {
    const r = render(
      <>
        <nav />
        <Panel id="a" />
      </>,
    );
    const nav = document.querySelector("nav")!;
    expect(seen.a.keys).toBeUndefined();
    await act(async () => seen.a.toggle());
    expect(seen.a).toMatchObject({ on: true, ownCover: true });
    expect(nav.hasAttribute("inert")).toBe(true);
    act(() => seen.a.exit());
    expect(nav.hasAttribute("inert")).toBe(false);
    await act(async () => seen.a.toggle());
    r.rerender(<nav />);
    expect(pageFullscreen().on).toBe(false);
  });
});

describe("the keys", () => {
  function Keys({ on = true }: { on?: boolean }) {
    useFullscreenKey(on);
    return (
      <>
        <textarea aria-label="program" onKeyDown={() => heard()} />
        <div role="dialog">
          <button type="button">in a dialog</button>
        </div>
      </>
    );
  }
  const heard = vi.fn();
  const press = (at: Element, over: object = {}): boolean => fireEvent.keyDown(at, { key: "F11", shiftKey: true, ...over });

  it("is that chord alone", () => {
    const e = { key: "F11", shiftKey: true, ctrlKey: false, altKey: false, metaKey: false };
    expect(isFullscreenKey(e)).toBe(true);
    for (const over of [{ shiftKey: false }, { ctrlKey: true }, { altKey: true }, { metaKey: true }, { key: "F6" }]) expect(isFullscreenKey({ ...e, ...over })).toBe(false);
    const w = { ...e, ctrlKey: true };
    expect(isWholeFullscreenKey(w)).toBe(true);
    for (const over of [{ shiftKey: false }, { ctrlKey: false }, { altKey: true }, { metaKey: true }, { key: "F6" }]) expect(isWholeFullscreenKey({ ...w, ...over })).toBe(false);
  });

  it("with Ctrl it is the whole page, and back; a browser that cannot leaves the key to the program", async () => {
    heard.mockClear();
    const r = render(<Keys />);
    const program = r.getByLabelText("program");
    await act(async () => void expect(press(program, { ctrlKey: true })).toBe(true));
    expect(heard).toHaveBeenCalledTimes(1);
    expect(pageFullscreen()).toMatchObject({ on: false, whole: false });
    __resetPageFullscreen();
    browser();
    await act(async () => void expect(press(program, { ctrlKey: true })).toBe(false));
    expect(pageFullscreen()).toMatchObject({ on: false, whole: true });
    await act(async () => void expect(press(program, { ctrlKey: true, repeat: true })).toBe(false));
    expect(pageFullscreen().whole).toBe(true);
    await act(async () => void press(program, { ctrlKey: true }));
    expect(pageFullscreen().whole).toBe(false);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("enters and leaves before the program sees it; a key held down counts once; not in a dialog; not while it is off", async () => {
    heard.mockClear();
    const r = render(<Keys />);
    const program = r.getByLabelText("program");
    await act(async () => void expect(press(program)).toBe(false));
    expect(pageFullscreen().on).toBe(true);
    await act(async () => void expect(press(program, { repeat: true })).toBe(false));
    expect(pageFullscreen().on).toBe(true);
    await act(async () => void press(program));
    expect(pageFullscreen().on).toBe(false);
    expect(heard).not.toHaveBeenCalled();
    await act(async () => void expect(press(r.getByText("in a dialog"))).toBe(true));
    expect(pageFullscreen().on).toBe(false);
    r.rerender(<Keys on={false} />);
    await act(async () => void expect(press(program)).toBe(true));
    expect(pageFullscreen().on).toBe(false);
    expect(heard).toHaveBeenCalledTimes(1);
  });
});
