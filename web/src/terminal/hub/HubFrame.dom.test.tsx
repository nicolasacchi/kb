// @vitest-environment jsdom
//
// HUBSWITCH — the frame: desktop column + persisted toggle, phone = children only,
// and the shell child is not remounted when the terminal id changes.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

const m = vi.hoisted(() => ({ terms: { terms: [] as unknown[], isLoading: false, isError: false } }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import { HubFrame, SWITCH_AUTO_OPEN_MIN_WIDTH } from "./HubFrame";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { fixtureTerms } from "./switchTestKit";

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
  m.terms = { terms: fixtureTerms(), isLoading: false, isError: false };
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
  it("1599 with no stored choice: the closed icon handle, no rail, no column", () => {
    setWidth(SWITCH_AUTO_OPEN_MIN_WIDTH - 1);
    render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-rail")).toBeNull();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-frame").getAttribute("data-rail")).toBeNull();
    expect(screen.getByTestId("hub-frame").getAttribute("data-open")).toBe("0");
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
  });

  it("1600 with no stored choice: a rail of state marks (named, needs badge), no column, storage untouched", () => {
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("hub-rail")).toBeTruthy();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    const f = screen.getByTestId("hub-frame");
    expect(f.getAttribute("data-rail")).toBe("1");
    expect(f.getAttribute("data-open")).toBe("0");
    const marks = screen.getAllByTestId("hub-rail-mark");
    expect(marks.length).toBe(fixtureTerms().length);
    for (const mk of marks) {
      expect(mk.getAttribute("aria-label")).toMatch(/, (needs you|working|idle|ended|pinned)$/);
      expect(mk.getAttribute("title")).toBeTruthy();
      expect(mk.querySelector(".kb-statemark")).not.toBeNull();
    }
    expect(screen.getByTestId("hub-rail-needs").textContent).toContain("2");
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
  });

  it("a click on a rail mark opens the list and stores 1", () => {
    render(frame("t1", <Child tag="x" />));
    fireEvent.click(screen.getAllByTestId("hub-rail-mark")[0]);
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    expect(screen.queryByTestId("hub-rail")).toBeNull();
    expect(screen.getByTestId("hub-frame").getAttribute("data-open")).toBe("1");
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
  });

  it("a click on the handle in the rail opens the list and stores 1", () => {
    render(frame("t1", <Child tag="x" />));
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
  });

  it("a stored 0 wins at 1600 and 1920: closed handle, no rail", () => {
    for (const w of [1600, 1920]) {
      setWidth(w);
      window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
      const r = render(frame("t1", <Child tag="x" />));
      expect(screen.queryByTestId("hub-rail")).toBeNull();
      expect(screen.queryByTestId("hub-switcher")).toBeNull();
      r.unmount();
    }
  });

  it("a stored 1 wins at 1599 and 1600: the open list, no rail", () => {
    for (const w of [SWITCH_AUTO_OPEN_MIN_WIDTH - 1, SWITCH_AUTO_OPEN_MIN_WIDTH]) {
      setWidth(w);
      window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
      const r = render(frame("t1", <Child tag="x" />));
      expect(screen.getByTestId("hub-switcher")).toBeTruthy();
      expect(screen.queryByTestId("hub-rail")).toBeNull();
      r.unmount();
    }
  });

  it("the handle is an icon button in every state: no text, no vertical-text class, a name that follows the state", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    const { unmount } = render(frame("t1", <Child tag="x" />));
    let t = screen.getByTestId("hub-switch-toggle");
    expect(t.textContent).toBe("");
    expect(t.querySelector("svg")).not.toBeNull();
    expect(t.className).toBe("kb-hubframe__toggle");
    expect(t.getAttribute("aria-label")).toBe("Hide terminals");
    expect(t.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(t);
    t = screen.getByTestId("hub-switch-toggle");
    expect(t.getAttribute("aria-label")).toBe("Terminals");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(t.textContent).toBe("");
    unmount();
  });

  it("a stored 0 at 1920 stays closed and a stored 1 below 1600 opens", () => {
    setWidth(1920);
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const a = render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    a.unmount();
    setWidth(1280);
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
  });

  it("the toggle collapses the column and persists to kb-term-switch-open", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    const { unmount } = render(frame("t1", <Child tag="x" />));
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("0");
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
    unmount();
    render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
  });

  it("below the auto-open width the column starts collapsed; a stored 1 opens it, a stored 0 closes it", () => {
    setWidth(SWITCH_AUTO_OPEN_MIN_WIDTH - 1);
    const { unmount } = render(frame("t1", <Child tag="x" />));
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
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
