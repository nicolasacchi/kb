// @vitest-environment jsdom
//
// HUBSWITCH — the frame: desktop column + persisted toggle, phone = children only,
// and the shell child is not remounted when the terminal id changes.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import { HubFrame, SWITCH_AUTO_OPEN_MIN_WIDTH } from "./HubFrame";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { mkTerm } from "./switchTestKit";

function stubMedia(matches: boolean): void {
  vi.stubGlobal(
    "matchMedia",
    (q: string) =>
      ({ matches, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
}

function Child({ tag }: { tag: string }) {
  return <div data-testid="child">{tag}</div>;
}

const frame = (id: string, child: React.ReactNode) => (
  <MemoryRouter>
    <HubFrame termId={id}>{child}</HubFrame>
  </MemoryRouter>
);

const widthBefore = window.innerWidth;
const setWidth = (w: number): void => {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: w });
};

beforeEach(() => {
  m.terms = { terms: [], isLoading: false, isError: false };
  window.localStorage.clear();
  stubMedia(false);
  setWidth(SWITCH_AUTO_OPEN_MIN_WIDTH);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  setWidth(widthBefore);
});

describe("HubFrame", () => {
  it("wide window, no stored choice: a 44 px rail, not the list; the handle says Terminals", () => {
    render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-frame").getAttribute("data-mode")).toBe("rail");
    expect(screen.getByTestId("hub-switch-rail")).toBeTruthy();
    const t = screen.getByTestId("hub-switch-toggle");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(t.getAttribute("aria-label")).toBe("Terminals");
  });

  it("the handle is an icon: no text and no vertical-text class", () => {
    render(frame("t1", <Child tag="x" />));
    const t = screen.getByTestId("hub-switch-toggle");
    expect(t.textContent).toBe("");
    expect(t.querySelector("svg")).not.toBeNull();
    expect(t.className).toBe("kb-hubframe__toggle");
  });

  it("the rail shows one StateMark per terminal and a needs-you badge; clicking it opens the list and stores 1", () => {
    m.terms = { terms: [mkTerm("a", { blocked: true }), mkTerm("b"), mkTerm("c", { pane_dead: true })], isLoading: false, isError: false };
    render(frame("b", <Child tag="x" />));
    const rail = screen.getByTestId("hub-switch-rail");
    expect(rail.querySelectorAll(".kb-statemark").length).toBe(3);
    expect(screen.getByTestId("hub-switch-rail-needs").textContent).toBe("1");
    expect(rail.getAttribute("aria-label")).toBe("Show terminals, 1 need you");
    fireEvent.click(rail);
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-label")).toBe("Hide terminals");
  });

  it("a stored 0 at 1920 stays closed (no rail), a stored 1 opens the list", () => {
    setWidth(1920);
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const a = render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-frame").getAttribute("data-mode")).toBe("closed");
    a.unmount();
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
  });

  it("the toggle collapses an open column and persists to kb-term-switch-open", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    const { unmount } = render(frame("t1", <Child tag="x" />));
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("0");
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
    unmount();
    render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
  });

  it("at 1280 the column is closed with no rail; a stored 1 opens it, a stored 0 closes it", () => {
    setWidth(1280);
    const { unmount } = render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
    unmount();
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    const second = render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    second.unmount();
    setWidth(SWITCH_AUTO_OPEN_MIN_WIDTH);
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-switch-rail")).toBeNull();
  });

  it("a collapsed column keeps the key listener (the keys do not depend on the column)", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(add.mock.calls.filter((c) => c[0] === "keydown").length).toBe(1);
  });

  it("phone: children only, no column, no toggle, no key listener", () => {
    stubMedia(true);
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("child")).toBeTruthy();
    expect(screen.queryByTestId("hub-frame")).toBeNull();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-switch-toggle")).toBeNull();
    expect(add.mock.calls.filter((c) => c[0] === "keydown")).toEqual([]);
  });

  it("the child element survives a termId change (no remount)", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    const { rerender } = render(frame("t1", <Child tag="x" />));
    const el = screen.getByTestId("child");
    const col = screen.getByTestId("hub-switcher");
    rerender(frame("t2", <Child tag="x" />));
    expect(screen.getByTestId("child")).toBe(el);
    expect(screen.getByTestId("hub-switcher")).toBe(col);
  });

  it("rotating across the breakpoint keeps the child element (no remount) and toggles only the column", () => {
    let phoneNow = false;
    const listeners = new Set<() => void>();
    vi.stubGlobal("matchMedia", (q: string) => ({
      get matches() {
        return phoneNow;
      },
      media: q,
      addEventListener: (_t: string, l: () => void) => listeners.add(l),
      removeEventListener: (_t: string, l: () => void) => listeners.delete(l),
      addListener() {},
      removeListener() {},
    }));
    render(frame("t1", <Child tag="x" />));
    const el = screen.getByTestId("child");
    expect(screen.getByTestId("hub-switch-toggle")).toBeTruthy();
    act(() => {
      phoneNow = true;
      listeners.forEach((l) => l());
    });
    expect(screen.queryByTestId("hub-switch-toggle")).toBeNull();
    expect(screen.getByTestId("child")).toBe(el);
    act(() => {
      phoneNow = false;
      listeners.forEach((l) => l());
    });
    expect(screen.getByTestId("hub-switch-toggle")).toBeTruthy();
    expect(screen.getByTestId("child")).toBe(el);
  });
});
