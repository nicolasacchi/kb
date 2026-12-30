// @vitest-environment jsdom
//
// HUBSWITCH — the frame: desktop column in two modes (open list / mini rail) with
// a persisted toggle, the rail's marks as links that switch, phone = children
// only, and the shell child is not remounted when the terminal id changes.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation, useNavigationType } from "react-router-dom";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  prepare: vi.fn(),
  peek: vi.fn(),
  starts: vi.fn(),
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../enginePool", async () => ({ ...(await import("./openTestKit")), prepareTerminal: m.prepare }));
vi.mock("../useOpenTerminals", () => import("./openTestKit"));
vi.mock("../starts/useTermStarts", () => ({ useTermStarts: m.starts }));
vi.mock("../peek", () => ({
  usePeekTrigger: (...args: unknown[]) => {
    m.peek(...args);
    return { onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} };
  },
}));

import { HubFrame } from "./HubFrame";
import { hold, resetOpen } from "./openTestKit";
import { __resetMarks, setMarks } from "../notify/attention";
import { __resetRailLetters } from "./railLetters";
import { RAIL_FADE_PX } from "./railModel";
import { onLayout } from "../layoutSignal";
import { publishSplit } from "../split/splitPage";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { fromHubState } from "./termHub";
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

function Where() {
  const l = useLocation();
  const type = useNavigationType();
  return (
    <div data-testid="where" data-nav={type} data-state={JSON.stringify(l.state ?? null)}>
      {l.pathname + l.search}
    </div>
  );
}

const frame = (id: string, child: React.ReactNode, state?: unknown) => (
  <MemoryRouter initialEntries={[{ pathname: `/terminals/${id}`, state }]}>
    <HubFrame termId={id}>{child}</HubFrame>
    <Where />
  </MemoryRouter>
);

const widthBefore = window.innerWidth;
const setWidth = (w: number): void => {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: w });
};

const marks = (): HTMLElement[] => screen.getAllByTestId("hub-rail-mark");
const ended = (): HTMLElement => screen.getByTestId("hub-rail-ended");
const mark = (id: string): HTMLElement => {
  const el = marks().find((mk) => mk.getAttribute("data-term") === id);
  if (!el) throw new Error(`no rail mark for ${id}`);
  return el;
};

beforeEach(() => {
  m.terms = { terms: fixtureTerms(), isLoading: false, isError: false };
  m.prepare.mockClear();
  m.peek.mockClear();
  m.starts.mockClear();
  window.localStorage.clear();
  stubMedia(false);
});
afterEach(() => {
  cleanup();
  resetOpen();
  __resetRailLetters();
  act(() => __resetMarks());
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  setWidth(widthBefore);
});

describe("HubFrame modes", () => {
  it("with no stored choice the column is the mini rail at every width, and storage is untouched", () => {
    for (const w of [1024, 1280, 1599, 1600, 1920]) {
      setWidth(w);
      const r = render(frame("b", <Child tag="x" />));
      expect(screen.getByTestId("hub-rail"), `${w}`).toBeTruthy();
      expect(screen.queryByTestId("hub-switcher"), `${w}`).toBeNull();
      const f = screen.getByTestId("hub-frame");
      expect(f.getAttribute("data-rail"), `${w}`).toBe("1");
      expect(f.getAttribute("data-open"), `${w}`).toBe("0");
      expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded"), `${w}`).toBe("false");
      expect(window.localStorage.getItem(SWITCH_OPEN_KEY), `${w}`).toBeNull();
      r.unmount();
    }
  });

  it("a stored 0 is the rail and a stored 1 the open list, at any width", () => {
    for (const w of [1280, 1920]) {
      setWidth(w);
      window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
      const a = render(frame("b", <Child tag="x" />));
      expect(screen.getByTestId("hub-rail"), `${w}`).toBeTruthy();
      expect(screen.queryByTestId("hub-switcher"), `${w}`).toBeNull();
      a.unmount();
      window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
      const b = render(frame("b", <Child tag="x" />));
      expect(screen.getByTestId("hub-switcher"), `${w}`).toBeTruthy();
      expect(screen.queryByTestId("hub-rail"), `${w}`).toBeNull();
      const f = screen.getByTestId("hub-frame");
      expect(f.getAttribute("data-open"), `${w}`).toBe("1");
      expect(f.getAttribute("data-rail"), `${w}`).toBeNull();
      b.unmount();
    }
  });

  it("the handle toggles between the list and the rail and persists to kb-term-switch-open", () => {
    const { unmount } = render(frame("b", <Child tag="x" />));
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    expect(screen.queryByTestId("hub-rail")).toBeNull();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("true");
    unmount();
    // The choice survives a remount.
    render(frame("b", <Child tag="x" />));
    expect(screen.getByTestId("hub-switcher")).toBeTruthy();
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("0");
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-rail")).toBeTruthy();
    expect(screen.getByTestId("hub-switch-toggle").getAttribute("aria-expanded")).toBe("false");
  });

  it("the handle tells the layout signal about each toggle (the left column); mounting in either mode tells it nothing", () => {
    const heard: string[] = [];
    const stop = onLayout((cause) => heard.push(cause));
    try {
      const { unmount } = render(frame("b", <Child tag="x" />));
      expect(heard).toEqual([]);
      fireEvent.click(screen.getByTestId("hub-switch-toggle"));
      expect(heard).toEqual(["left-column"]);
      unmount();
      // Mounted again with the list stored open.
      render(frame("b", <Child tag="x" />));
      expect(heard).toEqual(["left-column"]);
      fireEvent.click(screen.getByTestId("hub-switch-toggle"));
      expect(heard).toEqual(["left-column", "left-column"]);
    } finally {
      stop();
    }
  });

  it("the handle is an icon button in both modes: no text, a name that says what it will do", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    render(frame("b", <Child tag="x" />));
    let t = screen.getByTestId("hub-switch-toggle");
    expect(t.textContent).toBe("");
    expect(t.querySelector("svg")).not.toBeNull();
    expect(t.className).toBe("kb-hubframe__toggle");
    expect(t.getAttribute("aria-label")).toBe("Collapse terminals");
    expect(t.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(t);
    t = screen.getByTestId("hub-switch-toggle");
    expect(t.getAttribute("aria-label")).toBe("Expand terminals");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(t.textContent).toBe("");
  });

  it("a collapsed column keeps the key listener (the keys do not depend on the column)", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(add.mock.calls.filter((c) => c[0] === "keydown").length).toBe(1);
  });

  it("phone: children only, no column, no rail, no toggle, no key listener", () => {
    stubMedia(true);
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("child")).toBeTruthy();
    expect(screen.queryByTestId("hub-frame")).toBeNull();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-rail")).toBeNull();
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

// Fixture, open terminal b (project p1): this project = a (needs), b (working);
// everywhere = e (needs), c (working); ended = d.
describe("HubFrame mini rail", () => {
  /** The rail in order: a terminal's id, "|" for a separator, "+n" for the button of n ended ones. */
  const kinds = (): string[] =>
    [...screen.getByTestId("hub-rail").querySelectorAll("[data-rail-mark], [role='separator'], [data-rail-ended]")].map(
      (el) => el.getAttribute("data-term") ?? (el.tagName === "BUTTON" ? `+${el.textContent}` : "|"),
    );

  it("shows one mark per live terminal in the list's order: this project, everywhere; then the ended ones as one button", () => {
    render(frame("b", <Child tag="x" />));
    expect(marks().map((mk) => mk.getAttribute("data-term"))).toEqual(["a", "b", "e", "c"]);
    expect(marks().map((mk) => mk.getAttribute("data-run"))).toEqual(["needs", "working", "needs", "working"]);
    // One separator between the two live groups, one before the ended button.
    expect(kinds()).toEqual(["a", "b", "|", "e", "c", "|", "+1"]);
  });

  describe("the Open group", () => {
    it("leads the rail in opening order, then a separator; its marks are nowhere else", () => {
      hold(["c", "b"]);
      render(frame("b", <Child tag="x" />));
      expect(kinds()).toEqual(["c", "b", "|", "a", "|", "e", "|", "+1"]);
      const open = screen.getByRole("group", { name: "Open" });
      expect([...open.querySelectorAll("[data-rail-mark]")]).toEqual([mark("c"), mark("b")]);
      expect(marks().filter((mk) => mk.getAttribute("aria-current") === "page")).toEqual([mark("b")]);
      // 44 px have no room for a second control: no button hides beside a mark.
      expect([...screen.getByTestId("hub-rail-marks").querySelectorAll("button")]).toEqual([ended()]);
    });

    it("the arrow keys walk it like the rest of the rail, from the one tab stop", () => {
      hold(["c", "b"]);
      render(frame("b", <Child tag="x" />));
      expect(marks().filter((mk) => mk.tabIndex === 0)).toEqual([mark("b")]);
      act(() => mark("b").focus());
      fireEvent.keyDown(mark("b"), { key: "ArrowDown" });
      expect(document.activeElement).toBe(mark("a"));
      fireEvent.keyDown(mark("a"), { key: "Home" });
      expect(document.activeElement).toBe(mark("c"));
    });

    it("one held terminal makes no group", () => {
      hold(["c"]);
      render(frame("b", <Child tag="x" />));
      expect(screen.queryByTestId("hub-rail-open")).toBeNull();
      expect(kinds()).toEqual(["a", "b", "|", "e", "c", "|", "+1"]);
    });

    it("no separator dangles when every terminal is held", () => {
      hold(["a", "b", "c", "d", "e"]);
      render(frame("b", <Child tag="x" />));
      expect(kinds()).toEqual(["a", "b", "c", "d", "e"]);
    });

    it("a terminal that parks or falls asleep renders no mark again; one that opens renders its own only", () => {
      hold(["a", "b"]);
      render(frame("b", <Child tag="x" />));
      m.peek.mockClear();
      act(() => hold(["a", "b"], { asleep: true }));
      expect(m.peek).not.toHaveBeenCalled();
      act(() => hold(["a", "b", "c"]));
      expect(new Set(m.peek.mock.calls.map((call) => call[0]))).toEqual(new Set(["c"]));
    });
  });

  it("a mark draws its run state and is named title, run word and project, with no native tooltip", () => {
    render(frame("b", <Child tag="x" />));
    expect(mark("a").getAttribute("aria-label")).toBe("p1, claude, 00:01, needs you, p1");
    expect(mark("b").getAttribute("aria-label")).toBe("p1, claude, 00:05, working, p1");
    for (const mk of marks()) {
      expect(mk.hasAttribute("title")).toBe(false);
      const drawn = mk.querySelector(".kb-statemark");
      expect(drawn?.getAttribute("data-state")).toBe(mk.getAttribute("data-run"));
    }
  });

  it("only the open terminal's mark is aria-current=page", () => {
    render(frame("b", <Child tag="x" />));
    expect(marks().filter((mk) => mk.getAttribute("aria-current") === "page").map((mk) => mk.getAttribute("data-term"))).toEqual(["b"]);
  });

  it("a click on a mark switches to its terminal (a push) and does not open the list", () => {
    render(frame("b", <Child tag="x" />));
    expect(mark("c").getAttribute("href")).toBe("/terminals/c");
    fireEvent.click(mark("c"));
    const where = screen.getByTestId("where");
    expect(where.textContent).toBe("/terminals/c");
    expect(where.getAttribute("data-nav")).toBe("PUSH");
    expect(where.getAttribute("data-state")).toBe("null");
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.getByTestId("hub-rail")).toBeTruthy();
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBeNull();
  });

  it("a switch from an entry reached from the hub carries the marker one deeper", () => {
    render(frame("b", <Child tag="x" />, fromHubState(1)));
    fireEvent.click(mark("a"));
    const where = screen.getByTestId("where");
    expect(where.textContent).toBe("/terminals/a");
    expect(JSON.parse(where.getAttribute("data-state") ?? "null")).toEqual(fromHubState(2));
  });

  it("a click on the open terminal's own mark adds no entry and leaves the marker's depth alone", () => {
    render(frame("b", <Child tag="x" />, fromHubState(1)));
    const where = screen.getByTestId("where");
    fireEvent.click(mark("b"));
    fireEvent.click(mark("b"));
    expect(where.textContent).toBe("/terminals/b");
    expect(where.getAttribute("data-nav")).not.toBe("PUSH");
    expect(JSON.parse(where.getAttribute("data-state") ?? "null")).toEqual(fromHubState(1));
    // The next real switch is still exactly one deeper.
    fireEvent.click(mark("a"));
    expect(where.getAttribute("data-nav")).toBe("PUSH");
    expect(JSON.parse(where.getAttribute("data-state") ?? "null")).toEqual(fromHubState(2));
  });

  it("shows how many terminals need you, and no badge when none does", () => {
    const { unmount } = render(frame("b", <Child tag="x" />));
    expect(screen.getByTestId("hub-rail-needs").textContent).toBe("2 need you");
    unmount();
    m.terms = { terms: fixtureTerms().filter((t) => t.id !== "e"), isLoading: false, isError: false };
    const one = render(frame("b", <Child tag="x" />));
    expect(screen.getByTestId("hub-rail-needs").textContent).toBe("1 needs you");
    expect(screen.getByTestId("hub-rail-needs").title).toBe("1 needs you");
    one.unmount();
    m.terms = { terms: fixtureTerms().filter((t) => !t.blocked), isLoading: false, isError: false };
    render(frame("b", <Child tag="x" />));
    expect(screen.queryByTestId("hub-rail-needs")).toBeNull();
  });

  it("the open terminal's mark is the one tab stop; arrows, Home and End move focus between marks", () => {
    render(frame("b", <Child tag="x" />));
    expect(marks().filter((mk) => mk.tabIndex === 0).map((mk) => mk.getAttribute("data-term"))).toEqual(["b"]);
    act(() => mark("b").focus());
    fireEvent.keyDown(mark("b"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(mark("e"));
    fireEvent.keyDown(mark("e"), { key: "ArrowUp" });
    expect(document.activeElement).toBe(mark("b"));
    fireEvent.keyDown(mark("b"), { key: "End" });
    expect(document.activeElement).toBe(mark("c"));
    fireEvent.keyDown(mark("c"), { key: "ArrowDown" }); // the last mark: nowhere to go
    expect(document.activeElement).toBe(mark("c"));
    // The ended button is a tab stop of its own, as the list's Ended line is.
    expect(ended().tabIndex).toBe(0);
    fireEvent.keyDown(mark("c"), { key: "Home" });
    expect(document.activeElement).toBe(mark("a"));
    // The tab stop follows focus while focus is in the rail...
    expect(marks().filter((mk) => mk.tabIndex === 0).map((mk) => mk.getAttribute("data-term"))).toEqual(["a"]);
    // ...and returns to the open terminal once focus leaves it.
    fireEvent.focusOut(mark("a"), { relatedTarget: screen.getByTestId("hub-switch-toggle") });
    expect(marks().filter((mk) => mk.tabIndex === 0).map((mk) => mk.getAttribute("data-term"))).toEqual(["b"]);
  });

  it("an asking or finished terminal carries a corner dot, and its name says so", () => {
    act(() =>
      setMarks({
        c: { asks: true, finishedUnseen: false },
        a: { asks: false, finishedUnseen: true },
      }),
    );
    render(frame("b", <Child tag="x" />));
    expect(mark("c").getAttribute("aria-label")).toBe("p2, claude, 00:03, working, p2, asks for you");
    expect(mark("c").querySelector('[data-testid="hub-rail-dot"]')?.getAttribute("data-kind")).toBe("asks");
    expect(mark("a").getAttribute("aria-label")).toBe("p1, claude, 00:01, needs you, p1, finished");
    expect(mark("a").querySelector('[data-testid="hub-rail-dot"]')?.getAttribute("data-kind")).toBe("finished");
    expect(mark("e").querySelector('[data-testid="hub-rail-dot"]')).toBeNull();
    // A mark written later shows without a remount.
    act(() => setMarks({ e: { asks: true, finishedUnseen: false } }));
    expect(mark("e").getAttribute("aria-label")).toBe("p2, claude, 00:00, needs you, p2, asks for you");
    expect(mark("c").querySelector('[data-testid="hub-rail-dot"]')).toBeNull();
  });

  describe("tiles", () => {
    const letters = (): Record<string, string> =>
      Object.fromEntries(
        marks().map((mk) => [mk.getAttribute("data-term"), mk.querySelector('[data-testid="hub-rail-letters"]')?.textContent ?? ""]),
      );
    const label = (names: Record<string, string>): void => {
      m.terms = {
        terms: fixtureTerms().map((t) => ({ ...t, label: names[t.id] ?? null, pinned: false })),
        isLoading: false,
        isError: false,
      };
    };

    it("each has two letters of its own, from its title or else its project, hidden from the name", () => {
      label({ a: "Fix the login", b: "Fix login" });
      render(frame("b", <Child tag="x" />));
      // e and c have no name of their own: both take their project's letters, and still differ.
      expect(letters()).toEqual({ a: "FL", b: "F2", e: "P2", c: "P3" });
      for (const mk of marks()) {
        expect(mk.querySelector('[data-testid="hub-rail-letters"]')?.getAttribute("aria-hidden")).toBe("true");
      }
      expect(mark("a").getAttribute("aria-label")).toBe("Fix the login, needs you, p1");
    });

    it("one that changes its place keeps its letters", () => {
      label({ a: "Fix the login", b: "Fix login" });
      const { rerender } = render(frame("b", <Child tag="x" />));
      const before = letters();
      act(() => hold(["c", "b"]));
      rerender(frame("c", <Child tag="x" />));
      expect(marks()[0]).toBe(mark("c"));
      expect(letters()).toEqual(before);
    });

    it("one keeps its letters when the list was open meanwhile, also when its twin has ended", () => {
      label({ a: "Fix login", b: "Fix login" });
      const { rerender } = render(frame("b", <Child tag="x" />));
      expect(letters()).toMatchObject({ a: "FL", b: "F2" });
      m.terms = {
        terms: fixtureTerms().map((t) => ({ ...t, label: t.id < "c" ? "Fix login" : null, pinned: false, pane_dead: t.pane_dead || t.id === "a" })),
        isLoading: false,
        isError: false,
      };
      rerender(frame("b", <Child tag="x" />));
      expect(letters()).toMatchObject({ b: "F2" });
      fireEvent.click(screen.getByTestId("hub-switch-toggle"));
      expect(screen.queryByTestId("hub-rail")).toBeNull();
      fireEvent.click(screen.getByTestId("hub-switch-toggle"));
      expect(letters()).toMatchObject({ b: "F2" });
      expect(letters().a).toBeUndefined();
    });

    it("the terminals of one project share a colour, a token of the theme", () => {
      render(frame("b", <Child tag="x" />));
      const hue = (id: string): string => mark(id).style.getPropertyValue("--hubrail-hue");
      expect(hue("a")).toMatch(/^var\(--prov-hue-\d\)$/);
      expect(hue("b")).toBe(hue("a"));
      expect(hue("e")).toBe(hue("c"));
      expect(hue("e")).not.toBe(hue("a"));
    });
  });

  describe("the ended terminals", () => {
    const allEnded = (): void => {
      m.terms = { terms: fixtureTerms().map((t) => ({ ...t, pane_dead: t.id !== "b" })), isLoading: false, isError: false };
    };

    it("are one button that says how many", () => {
      allEnded();
      render(frame("b", <Child tag="x" />));
      expect(kinds()).toEqual(["b", "|", "+4"]);
      expect(ended()).toBe(screen.getByRole("button", { name: "4 ended: show them" }));
      expect(ended().title).toBe("4 ended: show them");
    });

    it("no button when there are none", () => {
      m.terms = { terms: fixtureTerms().filter((t) => !t.pane_dead), isLoading: false, isError: false };
      render(frame("b", <Child tag="x" />));
      expect(screen.queryByTestId("hub-rail-ended")).toBeNull();
      expect(kinds()).toEqual(["a", "b", "|", "e", "c"]);
    });

    it("the current one, one this tab holds and the one beside the current one keep their own mark", () => {
      allEnded();
      hold(["c"]);
      const { unmount } = render(frame("d", <Child tag="x" />));
      expect(kinds().filter((k) => k !== "|").sort()).toEqual(["+2", "b", "c", "d"].sort());
      expect(mark("d").getAttribute("aria-current")).toBe("page");
      expect(mark("d").getAttribute("aria-label")).toBe("p2, claude, 00:06, ended, p2");
      unmount();
      act(() => publishSplit({ pageId: "b", ids: ["b", "e"], active: "b", shown: ["b", "e"], activate: () => undefined }));
      try {
        render(frame("b", <Child tag="x" />));
        expect(mark("e").hasAttribute("data-beside")).toBe(true);
        expect(kinds()).toContain("+2");
      } finally {
        cleanup();
        publishSplit(null);
      }
    });

    it("a click opens the list with the ended ones unfolded and the focus on the first; only the list is stored", () => {
      allEnded();
      render(frame("b", <Child tag="x" />));
      act(() => ended().focus());
      const before = Object.keys(window.localStorage).sort();
      fireEvent.click(ended());
      const group = screen.getByTestId("switch-ended") as HTMLDetailsElement;
      expect(group.open).toBe(true);
      expect(document.activeElement).toBe(group.querySelector("[data-switch-row]"));
      expect((document.activeElement as HTMLElement).tabIndex).toBe(0);
      expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
      expect(Object.keys(window.localStorage).sort()).toEqual([...before, SWITCH_OPEN_KEY].sort());
      expect(screen.getByTestId("where").textContent).toBe("/terminals/b");
      // It was one wish: the list opened again by the handle has them folded, and takes no focus.
      const handle = screen.getByTestId("hub-switch-toggle");
      act(() => handle.focus());
      fireEvent.click(handle);
      fireEvent.click(handle);
      expect((screen.getByTestId("switch-ended") as HTMLDetailsElement).open).toBe(false);
      expect(document.activeElement).toBe(handle);
    });

    it("a terminal that ends while its mark has the focus hands it to the button", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      act(() => mark("c").focus());
      m.terms = { terms: fixtureTerms().map((t) => (t.id === "c" ? { ...t, pane_dead: true } : t)), isLoading: false, isError: false };
      rerender(frame("b", <Child tag="x" />));
      expect(kinds()).toContain("+2");
      expect(document.activeElement).toBe(ended());
    });
  });

  it("the foot links start a new session and open the Terminals page", () => {
    render(frame("b", <Child tag="x" />));
    const fresh = screen.getByRole("link", { name: "New session" });
    expect(fresh).toBe(screen.getByTestId("hub-rail-new"));
    // The launcher offers the open terminal's project first, and has its projects by then.
    expect(fresh.getAttribute("href")).toBe("/terminals?launch=1&from=b");
    expect(m.starts).toHaveBeenCalled();
    const all = screen.getByRole("link", { name: "All terminals" });
    expect(all).toBe(screen.getByTestId("hub-rail-all"));
    expect(all.getAttribute("href")).toBe("/terminals");
    fireEvent.click(all);
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });

  it("pressing a mark of another terminal prepares it; the open terminal's never does", () => {
    render(frame("b", <Child tag="x" />));
    fireEvent.pointerDown(mark("b"));
    fireEvent.keyDown(mark("b"), { key: "Enter" });
    expect(m.prepare).not.toHaveBeenCalled();
    fireEvent.pointerDown(mark("a"));
    expect(m.prepare.mock.calls).toEqual([["a"]]);
    fireEvent.keyDown(mark("c"), { key: "Enter" });
    expect(m.prepare.mock.calls).toEqual([["a"], ["c"]]);
    // Arrowing over a mark is not a press.
    fireEvent.keyDown(mark("e"), { key: "ArrowDown" });
    expect(m.prepare).toHaveBeenCalledTimes(2);
  });

  describe("scrolling", () => {
    /** Animation frames held until the test runs them. */
    function holdFrames(): { pending: () => number; run: () => void } {
      let queue: FrameRequestCallback[] = [];
      vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => queue.push(cb));
      vi.stubGlobal("cancelAnimationFrame", () => undefined);
      return {
        pending: () => queue.length,
        run: () => {
          const due = queue;
          queue = [];
          act(() => due.forEach((cb) => cb(0)));
        },
      };
    }

    const box = (): HTMLElement => screen.getByTestId("hub-rail-marks");
    const size = (el: HTMLElement, clientHeight: number, scrollHeight: number): void => {
      Object.defineProperty(el, "clientHeight", { configurable: true, value: clientHeight });
      Object.defineProperty(el, "scrollHeight", { configurable: true, value: scrollHeight });
    };
    const fades = (): string =>
      ["top", "bottom"].filter((edge) => box().hasAttribute(`data-fade-${edge}`)).join("+") || "none";

    it("fades only an edge that has more marks beyond it, following the scroll position", () => {
      const frames = holdFrames();
      render(frame("b", <Child tag="x" />));
      expect(fades()).toBe("none"); // everything fits
      size(box(), 100, 400);
      fireEvent.scroll(box());
      frames.run();
      expect(fades()).toBe("bottom");
      box().scrollTop = 150;
      fireEvent.scroll(box());
      frames.run();
      expect(fades()).toBe("top+bottom");
      box().scrollTop = 300;
      fireEvent.scroll(box());
      frames.run();
      expect(fades()).toBe("top");
    });

    it("measures once per animation frame however many scroll events arrive, and again on a window resize", () => {
      const frames = holdFrames();
      render(frame("b", <Child tag="x" />));
      size(box(), 100, 400);
      fireEvent.scroll(box());
      fireEvent.scroll(box());
      fireEvent.scroll(box());
      expect(frames.pending()).toBe(1);
      expect(fades()).toBe("none"); // nothing before the frame
      frames.run();
      expect(fades()).toBe("bottom");
      // The window grows until every mark fits: no fade left.
      size(box(), 400, 400);
      fireEvent(window, new Event("resize"));
      fireEvent(window, new Event("resize"));
      // The rail's one and the page's own (whether the terminal still has its room).
      expect(frames.pending()).toBe(2);
      frames.run();
      expect(fades()).toBe("none");
    });

    it("measures again when the terminals change", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      size(box(), 100, 400);
      m.terms = { terms: fixtureTerms().slice(0, 4), isLoading: false, isError: false };
      rerender(frame("b", <Child tag="x" />));
      expect(fades()).toBe("bottom");
    });

    /**
     * A fake layout: the marks' view is 0..100 on screen; in the scrolled content every mark is at 30..62
     * except `far`, at `farTop`..+32. Marks move with the box's scrollTop, as in a browser.
     */
    function layout(far: string): { farTop: number } {
      const at = { farTop: 300 };
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        let top = 0;
        let bottom = 100;
        if (this.getAttribute("data-testid") !== "hub-rail-marks") {
          const scrolled = this.closest<HTMLElement>('[data-testid="hub-rail-marks"]')?.scrollTop ?? 0;
          top = (this.getAttribute("data-term") === far ? at.farTop : 30) - scrolled;
          bottom = top + 32;
        }
        return { top, bottom, left: 0, right: 44, width: 44, height: bottom - top, x: 0, y: top, toJSON: () => ({}) };
      });
      return at;
    }
    /** The scroll that brings a mark whose content top is `top` just inside the 0..100 view, clear of the fade. */
    const intoView = (top: number): number => top + 32 - (100 - RAIL_FADE_PX);
    const changeTerms = (): void => {
      m.terms = { terms: fixtureTerms().map((t) => ({ ...t })), isLoading: false, isError: false };
    };

    it("on mount the open terminal's mark is scrolled into view; one already in view moves nothing", () => {
      layout("d");
      const a = render(frame("b", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
      a.unmount();
      render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
    });

    it("when the open terminal changes, its mark is scrolled into view", () => {
      layout("d");
      const { rerender } = render(frame("b", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
      // Back to a mark that is now above the view: the smallest move that clears the top fade.
      rerender(frame("b", <Child tag="x" />));
      expect(box().scrollTop).toBe(30 - RAIL_FADE_PX);
    });

    it("the open terminal's mark is scrolled into view when its row arrives after the rail", () => {
      layout("d");
      m.terms = { terms: [], isLoading: true, isError: false };
      const { rerender } = render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
    });

    it("keeps the open mark in sight while the layout settles, until the reader scrolls the rail", () => {
      const at = layout("d");
      const { rerender } = render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
      // More terminals arrive above it: the mark moved down, the rail follows.
      at.farTop = 340;
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(340));
      // The reader wheels the rail: from here a change elsewhere must not pull it back.
      fireEvent.wheel(box());
      box().scrollTop = 0;
      at.farTop = 400;
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
      // Opening another terminal follows again.
      box().scrollTop = 200;
      rerender(frame("b", <Child tag="x" />));
      expect(box().scrollTop).toBe(30 - RAIL_FADE_PX);
    });

    it("arrowing through the marks is the reader's scroll too", () => {
      const at = layout("d");
      const { rerender } = render(frame("d", <Child tag="x" />));
      act(() => mark("d").focus());
      fireEvent.keyDown(mark("d"), { key: "Home" });
      box().scrollTop = 0;
      at.farTop = 400;
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
    });

    it("a window resize brings the open mark back into view, one frame later", () => {
      const frames = holdFrames();
      const at = layout("d");
      render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
      at.farTop = 360;
      fireEvent(window, new Event("resize"));
      expect(box().scrollTop).toBe(intoView(300));
      frames.run();
      expect(box().scrollTop).toBe(intoView(360));
    });
  });

  describe("focus after a switch", () => {
    it("a focused mark that moves group on the switch keeps focus, as the open terminal's mark", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      act(() => mark("c").focus()); // in the second group; opening it makes its project the first
      rerender(frame("c", <Child tag="x" />));
      expect(marks().map((mk) => mk.getAttribute("data-term")).slice(0, 2)).toEqual(["e", "c"]);
      expect(document.activeElement).toBe(mark("c"));
      expect(mark("c").getAttribute("aria-current")).toBe("page");
    });

    it("with focus on the old open mark, focus moves to the newly open terminal's mark", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      act(() => mark("b").focus());
      rerender(frame("a", <Child tag="x" />));
      expect(document.activeElement).toBe(mark("a"));
    });

    it("a focused mark that joins Open keeps focus", () => {
      hold(["b"]);
      render(frame("b", <Child tag="x" />));
      act(() => mark("c").focus());
      act(() => hold(["b", "c"]));
      expect(screen.getByTestId("hub-rail-open").contains(mark("c"))).toBe(true);
      expect(document.activeElement).toBe(mark("c"));
    });

    it("focus outside the marks (the handle, a foot link, nothing) is left where it is", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      const handle = screen.getByTestId("hub-switch-toggle");
      act(() => handle.focus());
      rerender(frame("c", <Child tag="x" />));
      expect(document.activeElement).toBe(handle);
      const fresh = screen.getByTestId("hub-rail-new");
      act(() => fresh.focus());
      rerender(frame("a", <Child tag="x" />));
      expect(document.activeElement).toBe(fresh);
      act(() => fresh.blur());
      rerender(frame("b", <Child tag="x" />));
      expect(document.activeElement).toBe(document.body);
    });
  });

  it("every mark is a peek trigger on the right, disabled for the open terminal", () => {
    render(frame("b", <Child tag="x" />));
    expect(m.peek).toHaveBeenCalledWith("a", { disabled: false, side: "right" });
    expect(m.peek).toHaveBeenCalledWith("b", { disabled: true, side: "right" });
    expect(m.peek).not.toHaveBeenCalledWith("b", { disabled: false, side: "right" });
  });
});
