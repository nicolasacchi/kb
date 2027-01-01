// @vitest-environment jsdom
//
// HUBSWITCH — the frame: the desktop column in its three sizes and between them, what
// is kept of a choice, the small column's rows as links that switch, phone = children
// only, and the shell child is not remounted when the terminal id changes.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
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
import { resetPlacesForTest } from "../groups/heldPlaces";
import { __resetMarks, setMarks } from "../notify/attention";
import { __resetProjectIcons } from "./projectIcons";
import { __resetShortWords } from "./shortWords";
import { RAIL_FADE_PX } from "./railModel";
import { onLayout } from "../layoutSignal";
import { publishSplit } from "../split/splitPage";
import { COLUMN_KEY } from "../sideChoice";
import { SWITCH_OPEN_KEY } from "./switchModel";
import { fromHubState } from "./termHub";
import { __resetPaneRoom } from "../usePaneRoom";
import { setJumpChord } from "../switcher/jumpChord";
import { useColumnSize } from "./columnSize";
import { fixtureTerms } from "./switchTestKit";
import type { TermRow } from "../../api/terms";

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

const qc = new QueryClient();
const frame = (id: string, child: React.ReactNode, state?: unknown) => (
  <QueryClientProvider client={qc}>
    <MemoryRouter initialEntries={[{ pathname: `/terminals/${id}`, state }]}>
      <HubFrame termId={id}>{child}</HubFrame>
      <Where />
    </MemoryRouter>
  </QueryClientProvider>
);

const widthBefore = window.innerWidth;
const setWidth = (w: number): void => {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: w });
};

/** The rows in sight. */
const marks = (): HTMLElement[] => screen.getAllByTestId("switch-row").filter((el) => el.closest("[data-folded]") === null);
const ended = (): HTMLElement => screen.getByTestId("switch-ended-toggle");
const theFrame = (): HTMLElement => screen.getByTestId("hub-frame");
/** The width the page is laid out with, and the step it shows. */
const col = (): string => `${theFrame().style.getPropertyValue("--hub-col-w")} ${theFrame().dataset.level}`;
const SMALL = "84px 1";
const MEDIUM = "176px 4";
const LARGE = "252px 6";
const handleOf = (): HTMLElement => screen.getByTestId("hub-switch-toggle");
const mark = (id: string): HTMLElement => {
  const el = marks().find((mk) => mk.getAttribute("data-term") === id);
  if (!el) throw new Error(`no row in sight for ${id}`);
  return el;
};

beforeEach(() => {
  resetPlacesForTest();
  m.terms = { terms: fixtureTerms(), isLoading: false, isError: false };
  m.prepare.mockClear();
  m.peek.mockClear();
  m.starts.mockClear();
  window.localStorage.clear();
  __resetProjectIcons();
  __resetPaneRoom();
  setWidth(1920);
  stubMedia(false);
});
afterEach(() => {
  cleanup();
  resetOpen();
  __resetShortWords();
  act(() => __resetMarks());
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  setWidth(widthBefore);
});

describe("the column's sizes", () => {
  it("with no stored choice the column is small at every width, and storage is untouched", () => {
    for (const w of [1024, 1280, 1599, 1600, 1920]) {
      setWidth(w);
      const r = render(frame("b", <Child tag="x" />));
      expect(col(), `${w}`).toBe(SMALL);
      expect(window.localStorage.getItem(SWITCH_OPEN_KEY), `${w}`).toBeNull();
      expect(window.localStorage.getItem(COLUMN_KEY), `${w}`).toBeNull();
      r.unmount();
    }
  });

  it("a choice stored before there were sizes: an open list is the large column, a closed one the small", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const a = render(frame("b", <Child tag="x" />));
    expect(col()).toBe(SMALL);
    a.unmount();
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    render(frame("b", <Child tag="x" />));
    expect(col()).toBe(LARGE);
  });

  it("the handle goes from size to size, says where to, and keeps the choice", () => {
    const { unmount } = render(frame("b", <Child tag="x" />));
    const stored = (): (string | null)[] => [COLUMN_KEY, SWITCH_OPEN_KEY].map((k) => window.localStorage.getItem(k));
    expect(handleOf().getAttribute("aria-label")).toBe("Make the left column medium");
    fireEvent.click(handleOf());
    expect([col(), ...stored()]).toEqual([MEDIUM, "176", "0"]);
    expect(handleOf().getAttribute("aria-label")).toBe("Make the left column large");
    fireEvent.click(handleOf());
    // An older kb in this browser still opens its list.
    expect([col(), ...stored()]).toEqual([LARGE, "252", "1"]);
    expect(handleOf().getAttribute("aria-label")).toBe("Make the left column small");
    unmount();
    render(frame("b", <Child tag="x" />));
    expect(col()).toBe(LARGE);
    fireEvent.click(handleOf());
    expect([col(), ...stored()]).toEqual([SMALL, "84", "0"]);
  });

  it("a change of the size makes no row anew", () => {
    render(frame("b", <Child tag="x" />));
    const before = marks();
    fireEvent.click(handleOf());
    fireEvent.click(handleOf());
    expect(marks()).toEqual(before);
  });

  it("the handle tells the layout signal about each change; mounting at any size tells it nothing", () => {
    const heard: string[] = [];
    const stop = onLayout((cause) => heard.push(cause));
    try {
      const { unmount } = render(frame("b", <Child tag="x" />));
      expect(heard).toEqual([]);
      fireEvent.click(handleOf());
      expect(heard).toEqual(["left-column"]);
      unmount();
      render(frame("b", <Child tag="x" />));
      expect(heard).toEqual(["left-column"]);
    } finally {
      stop();
    }
  });

  it("the handle is an icon button, and its tooltip has the key", () => {
    render(frame("b", <Child tag="x" />));
    expect(handleOf().textContent).toBe("");
    expect(handleOf().querySelector("svg")).not.toBeNull();
    expect(handleOf().title).toBe("Make the left column medium (Alt+Shift+J)");
    expect(handleOf().getAttribute("aria-keyshortcuts")).toBe("Alt+Shift+J");
  });

  describe("its key", () => {
    const press = (init: KeyboardEventInit, on: Element = document.body): boolean => fireEvent.keyDown(on, init);
    const J = { key: "J", code: "KeyJ", altKey: true, shiftKey: true };
    afterEach(() => void setJumpChord("alt+j"));

    it("goes to the next size, and the terminal does not get it", () => {
      const got = vi.fn();
      render(frame("b", <textarea data-testid="pane" onKeyDown={got} />));
      const pane = screen.getByTestId("pane");
      act(() => pane.focus());
      expect(press(J, pane)).toBe(false);
      expect(col()).toBe(MEDIUM);
      expect(got).not.toHaveBeenCalled();
      expect(document.activeElement).toBe(pane);
      // Held down it does not run through the sizes, and without Shift it is the list's.
      press({ ...J, repeat: true }, pane);
      press({ ...J, shiftKey: false }, pane);
      expect(col()).toBe(MEDIUM);
    });

    it("follows the key of the list, and is off with it", () => {
      render(frame("b", <Child tag="x" />));
      act(() => void setJumpChord("alt+/"));
      press(J);
      expect(col()).toBe(SMALL);
      press({ key: "?", code: "Slash", altKey: true, shiftKey: true });
      expect(col()).toBe(MEDIUM);
      act(() => void setJumpChord("off"));
      press({ key: "?", code: "Slash", altKey: true, shiftKey: true });
      expect(col()).toBe(MEDIUM);
      expect(handleOf().title).toBe("Make the left column large");
    });

    it("is a dialog's while one has the focus", () => {
      render(
        frame(
          "b",
          <div role="dialog">
            <button data-testid="in">x</button>
          </div>,
        ),
      );
      press(J, screen.getByTestId("in"));
      expect(col()).toBe(SMALL);
    });
  });

  it("the list of terminals and the palette have the same change to offer, while there is a column", () => {
    const Elsewhere = (): React.ReactElement => {
      const size = useColumnSize();
      return <button data-testid="elsewhere" onClick={size?.go}>{size?.next ?? "none"}</button>;
    };
    const { unmount } = render(frame("b", <Elsewhere />));
    expect(screen.getByTestId("elsewhere").textContent).toBe("medium");
    fireEvent.click(screen.getByTestId("elsewhere"));
    expect(col()).toBe(MEDIUM);
    expect(screen.getByTestId("elsewhere").textContent).toBe("large");
    unmount();
    stubMedia(true);
    render(frame("b", <Elsewhere />));
    expect(screen.getByTestId("elsewhere").textContent).toBe("none");
  });

  it("a control that goes with the large size hands its focus to its row", () => {
    window.localStorage.setItem(COLUMN_KEY, "252");
    hold(["b", "c"]);
    render(frame("b", <Child tag="x" />));
    act(() => mark("c").parentElement?.querySelector<HTMLElement>('[data-testid="switch-disconnect"]')?.focus());
    fireEvent.keyDown(document.activeElement as Element, { key: "J", code: "KeyJ", altKey: true, shiftKey: true });
    expect(col()).toBe(SMALL);
    expect(document.activeElement).toBe(mark("c"));
  });
});

describe("the column's edge", () => {
  const edge = (): HTMLElement => screen.getByTestId("hub-column-edge");
  let frames: FrameRequestCallback[] = [];
  const runFrames = (): void => {
    const due = frames;
    frames = [];
    act(() => due.forEach((cb) => cb(0)));
  };
  const at = (clientX: number): object => ({ clientX, button: 0, pointerId: 1 });
  let heard: string[] = [];
  let stop: () => void = () => undefined;
  let writes: string[] = [];

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));
    vi.stubGlobal("cancelAnimationFrame", (n: number) => void frames.splice(n - 1, 1));
    // jsdom has no PointerEvent: its fields come through a mouse event.
    vi.stubGlobal("PointerEvent", MouseEvent);
    heard = [];
    stop = onLayout((cause) => heard.push(`${cause} ${col()}`));
    writes = [];
    const set = Storage.prototype.setItem;
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, k: string, v: string) {
      if (k !== "kb-term-project-icons") writes.push(`${k}=${v}`);
      set.call(this, k, v);
    });
  });
  afterEach(() => {
    stop();
    vi.useRealTimers();
  });

  it("follows a drag without drawing a row, once a frame, and is told and kept once at the end", () => {
    render(frame("b", <Child tag="x" />));
    m.peek.mockClear();
    fireEvent.pointerDown(edge(), at(84));
    for (let x = 90; x <= 150; x += 1) fireEvent.pointerMove(edge(), at(x));
    expect(frames).toHaveLength(1);
    expect(col()).toBe(SMALL);
    runFrames();
    expect(col()).toBe("150px 3");
    expect(edge().getAttribute("aria-valuenow")).toBe("150");
    expect([writes, heard, m.peek.mock.calls]).toEqual([[], [], []]);
    fireEvent.pointerMove(edge(), at(204));
    // The last place counts, also when its frame never came.
    fireEvent.pointerUp(edge(), at(204));
    expect(col()).toBe("204px 4");
    expect(writes).toEqual([`${COLUMN_KEY}=204`, `${SWITCH_OPEN_KEY}=0`]);
    // Told when the page is laid out for it already.
    expect(heard).toEqual(["left-edge 204px 4"]);
    // The rows say the same at 204 as at 84: none was drawn for the drag either.
    expect(m.peek).not.toHaveBeenCalled();
  });

  it("takes one of the three sizes when it is near it, and stops at the least and the most", () => {
    render(frame("b", <Child tag="x" />));
    const dragTo = (x: number): string => {
      const from = parseInt(theFrame().style.getPropertyValue("--hub-col-w"), 10);
      fireEvent.pointerDown(edge(), at(from));
      fireEvent.pointerMove(edge(), at(x));
      runFrames();
      fireEvent.pointerUp(edge(), at(x));
      return col();
    };
    expect(dragTo(169)).toBe(MEDIUM);
    expect(dragTo(246)).toBe(LARGE);
    expect(dragTo(900)).toBe("420px 6");
    expect(dragTo(10)).toBe(SMALL);
    setWidth(700);
    expect(dragTo(900)).toBe("280px 6");
  });

  it("a press that does not move, or comes back, changes nothing", () => {
    render(frame("b", <Child tag="x" />));
    fireEvent.pointerDown(edge(), at(84));
    fireEvent.pointerMove(edge(), at(86));
    fireEvent.pointerUp(edge(), at(86));
    fireEvent.pointerDown(edge(), at(84));
    fireEvent.pointerMove(edge(), at(140));
    runFrames();
    fireEvent.pointerMove(edge(), at(84));
    fireEvent.pointerUp(edge(), at(84));
    expect(col()).toBe(SMALL);
    expect([writes, heard]).toEqual([[], []]);
  });

  it("a double click goes to the next size, and from the largest to the smallest", () => {
    render(frame("b", <Child tag="x" />));
    const twice = (): string => {
      for (const _ of [1, 2]) {
        fireEvent.pointerDown(edge(), at(84));
        fireEvent.pointerUp(edge(), at(85));
      }
      fireEvent.doubleClick(edge());
      return col();
    };
    expect([twice(), twice(), twice()]).toEqual([MEDIUM, LARGE, SMALL]);
    expect(writes.filter((w) => w.startsWith(COLUMN_KEY))).toEqual([`${COLUMN_KEY}=176`, `${COLUMN_KEY}=252`, `${COLUMN_KEY}=84`]);
  });

  it("the arrow keys move it, Home and End go to the ends; told once after the run", () => {
    render(frame("b", <Child tag="x" />));
    for (const key of ["ArrowRight", "ArrowRight", "ArrowRight", "ArrowLeft"]) fireEvent.keyDown(edge(), { key });
    expect(col()).toBe("100px 1");
    expect([writes, heard]).toEqual([[], []]);
    act(() => void vi.advanceTimersByTime(300));
    expect(writes[0]).toBe(`${COLUMN_KEY}=100`);
    expect(heard).toEqual(["left-edge 100px 1"]);
    fireEvent.keyDown(edge(), { key: "End" });
    expect(col()).toBe("420px 6");
    fireEvent.keyDown(edge(), { key: "Home" });
    expect(col()).toBe(SMALL);
  });

  it("a control that asks for the width the keys have just reached tells the terminal that its box has moved", () => {
    window.localStorage.setItem(COLUMN_KEY, "252");
    render(frame("b", <Child tag="x" />));
    writes = [];
    fireEvent.keyDown(edge(), { key: "Home" });
    fireEvent.click(handleOf());
    act(() => void vi.advanceTimersByTime(300));
    // Not "left-column": that one is told before the box moves, and waits for a move that would not come.
    expect(heard).toEqual(["left-edge 84px 1"]);
    expect(col()).toBe(SMALL);
    expect(writes).toEqual([`${COLUMN_KEY}=84`, `${SWITCH_OPEN_KEY}=0`]);
  });

  it("keys not told yet are kept when the page goes", () => {
    const { unmount } = render(frame("b", <Child tag="x" />));
    fireEvent.keyDown(edge(), { key: "ArrowRight" });
    stop(); // it reads the page, which is gone by then
    unmount();
    expect(writes).toEqual([`${COLUMN_KEY}=92`, `${SWITCH_OPEN_KEY}=0`]);
  });

  it("says what it is, where it stands and how far it goes", () => {
    window.localStorage.setItem(COLUMN_KEY, "176");
    render(frame("b", <Child tag="x" />));
    const said = (): (string | null)[] => ["aria-valuemin", "aria-valuemax", "aria-valuenow", "aria-valuetext"].map((a) => edge().getAttribute(a));
    expect(screen.getByRole("separator", { name: "Width of the left column" })).toBe(edge());
    expect(said()).toEqual(["84", "420", "176", "176 px, medium"]);
    fireEvent.keyDown(edge(), { key: "ArrowRight" });
    expect(said()).toEqual(["84", "420", "184", "184 px"]);
  });
});

describe("the frame", () => {
  it("a small column keeps the key listener (the keys do not depend on the size)", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(add.mock.calls.filter((c) => c[0] === "keydown").length).toBe(1);
  });

  it("phone: children only, no column, no edge, no toggle, no key listener", () => {
    stubMedia(true);
    const add = vi.spyOn(document, "addEventListener");
    render(frame("t1", <Child tag="x" />));
    expect(screen.getByTestId("child")).toBeTruthy();
    expect(screen.queryByTestId("hub-frame")).toBeNull();
    expect(screen.queryByTestId("hub-switcher")).toBeNull();
    expect(screen.queryByTestId("hub-column-edge")).toBeNull();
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

// Fixture: p1 = a (needs), b (working); p2 = e (needs), c (working); ended = d. In each project the oldest is first.
describe("the small column", () => {
  /** What is in sight, in order: a terminal's id, "|" for a separator, "+n" for the button of n ended ones. */
  const kinds = (): string[] =>
    [...screen.getByTestId("hub-rail-marks").querySelectorAll("[data-switch-row], [role='separator'], [data-rail-ended]")]
      .filter((el) => el.closest("[data-folded]") === null)
      .map((el) => el.getAttribute("data-term") ?? (el.tagName === "BUTTON" ? `+${parseInt(el.getAttribute("aria-label") ?? "", 10)}` : "|"));

  it("shows one mark per live terminal in the list's order, then the ended ones as one button", () => {
    render(frame("b", <Child tag="x" />));
    expect(marks().map((mk) => mk.getAttribute("data-run"))).toEqual(["needs", "working", "needs", "working"]);
    // The pictures tell the projects apart: the one line is before the ended ones.
    expect(kinds()).toEqual(["a", "b", "e", "c", "|", "+1"]);
  });

  it("a named group leads and a line ends it: its rows have the pictures of their projects", () => {
    const grouped = (ids: string[]): void => {
      m.terms = {
        terms: fixtureTerms().map((t) => (ids.includes(t.id) ? { ...t, group: "g1", group_name: "Zebra" } : t)),
        isLoading: false,
        isError: false,
      };
    };
    grouped(["b", "c"]);
    const { rerender } = render(frame("b", <Child tag="x" />));
    expect(kinds()).toEqual(["c", "b", "|", "a", "e", "|", "+1"]);
    // With nothing after it but the ended ones there is one line, not two.
    grouped(["a", "b", "c", "e"]);
    act(() => resetPlacesForTest()); // a row waits for the next opening before it follows its group
    rerender(frame("b", <Child tag="x" />));
    expect(kinds()).toEqual(["e", "a", "c", "b", "|", "+1"]);
  });

  describe("the terminals this tab holds", () => {
    it("stay in their place, whichever is open", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      const before = kinds();
      act(() => hold(["c", "b"]));
      expect(kinds()).toEqual(before);
      rerender(frame("c", <Child tag="x" />));
      expect(kinds()).toEqual(before);
      expect(marks().filter((mk) => mk.getAttribute("aria-current") === "page")).toEqual([mark("c")]);
    });

    it("one that ended keeps its mark, after the live ones", () => {
      hold(["a", "b", "c", "d", "e"]);
      render(frame("b", <Child tag="x" />));
      expect(kinds()).toEqual(["a", "b", "e", "c", "|", "d"]);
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

  it("a click on a mark switches to its terminal (a push) and leaves the size alone", () => {
    render(frame("b", <Child tag="x" />));
    expect(mark("c").getAttribute("href")).toBe("/terminals/c");
    fireEvent.click(mark("c"));
    const where = screen.getByTestId("where");
    expect(where.textContent).toBe("/terminals/c");
    expect(where.getAttribute("data-nav")).toBe("PUSH");
    expect(where.getAttribute("data-state")).toBe("null");
    expect(col()).toBe(SMALL);
    expect(window.localStorage.getItem(COLUMN_KEY)).toBeNull();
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

  it("shows how many terminals need you, and shows no count when none does", () => {
    const { unmount } = render(frame("b", <Child tag="x" />));
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("2 need you");
    unmount();
    m.terms = { terms: fixtureTerms().filter((t) => t.id !== "e"), isLoading: false, isError: false };
    const one = render(frame("b", <Child tag="x" />));
    expect(screen.getByTestId("switch-needs-count").textContent).toBe("1 needs you");
    expect(screen.getByTestId("switch-needs-count").title).toBe("1 needs you");
    one.unmount();
    m.terms = { terms: fixtureTerms().filter((t) => !t.blocked), isLoading: false, isError: false };
    render(frame("b", <Child tag="x" />));
    // In the page for the large column only.
    expect(screen.getByTestId("switch-needs-count").className).toContain("kb-hubsw__more");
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
    // The tab stop follows focus while focus is in the column...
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

  describe("a row", () => {
    const word = (id: string): string => mark(id).querySelector('[data-testid="switch-word"]')?.textContent ?? "";
    const icon = (id: string): string | undefined => mark(id).querySelector<SVGElement>(".kb-projicon")?.dataset.icon;
    const words = (): Record<string, string> => Object.fromEntries(marks().map((mk) => [mk.dataset.term ?? "", word(mk.dataset.term ?? "")]));
    const label = (names: Record<string, string>): void => {
      m.terms = {
        terms: fixtureTerms().map((t) => ({ ...t, label: names[t.id] ?? null, pinned: false })),
        isLoading: false,
        isError: false,
      };
    };

    it("has one word of its own, from its name or else its program, and its number; neither is read out", () => {
      label({ a: "Fix the login", b: "Fix login" });
      render(frame("b", <Child tag="x" />));
      // e and c have no name of their own: both take their program's, and still differ.
      expect(words()).toEqual({ a: "Login", b: "Login 2", e: "Claude", c: "Claude 2" });
      expect(marks().map((mk) => mk.querySelector('[data-testid="switch-number"]')?.textContent)).toEqual(["1", "2", "3", "4"]);
      for (const mk of marks()) {
        for (const part of ["switch-word", "switch-number"]) {
          expect(mk.querySelector(`[data-testid="${part}"]`)?.getAttribute("aria-hidden")).toBe("true");
        }
      }
      expect(mark("a").getAttribute("aria-label")).toBe("Fix the login, needs you, p1");
    });

    it("has no number from the tenth on, and none once it ended", () => {
      const one = fixtureTerms()[1];
      m.terms = {
        terms: [...Array.from({ length: 11 }, (_, i) => ({ ...one, id: `t${i}`, session_id: `s${i}`, started_unix: 100 + i })), { ...one, id: "z", session_id: "sz", pane_dead: true }],
        isLoading: false,
        isError: false,
      };
      render(frame("z", <Child tag="x" />));
      expect(marks().map((mk) => mk.querySelector('[data-testid="switch-number"]')?.textContent ?? "")).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9", "", "", ""]);
    });

    it("one that changes its place keeps its word", () => {
      label({ a: "Fix the login", b: "Fix login" });
      const { rerender } = render(frame("b", <Child tag="x" />));
      const before = words();
      m.terms = {
        ...m.terms,
        terms: (m.terms.terms as TermRow[]).map((t) => ({ ...t, order_fixed: true, order_at: t.id === "b" ? 0 : 1 })),
      };
      rerender(frame("b", <Child tag="x" />));
      expect(marks()[0]).toBe(mark("b"));
      expect(words()).toEqual(before);
    });

    it("the terminals of one project share a picture and a colour, and another project has another one", () => {
      const { unmount } = render(frame("b", <Child tag="x" />));
      const hue = (id: string): string => mark(id).style.getPropertyValue("--hubsw-hue");
      expect(hue("a")).toMatch(/^var\(--prov-hue-\d\)$/);
      expect([hue("b"), icon("b")]).toEqual([hue("a"), icon("a")]);
      expect([hue("e"), icon("e")]).toEqual([hue("c"), icon("c")]);
      expect(icon("e")).not.toBe(icon("a"));
      const before = [icon("a"), icon("e")];
      unmount();
      __resetProjectIcons();
      render(frame("b", <Child tag="x" />));
      expect([icon("a"), icon("e")]).toEqual(before);
    });

    it("in the large column the picture of a project can be changed, for all its terminals and for good", () => {
      window.localStorage.setItem(COLUMN_KEY, "252");
      const { unmount } = render(frame("b", <Child tag="x" />));
      fireEvent.click(screen.getByRole("button", { name: "Picture of p1" }));
      const free = icon("a") === "anchor" || icon("e") === "anchor" ? "Leaf" : "Anchor";
      fireEvent.click(screen.getByRole("menuitem", { name: free }));
      expect([icon("a"), icon("b")]).toEqual([free.toLowerCase(), free.toLowerCase()]);
      unmount();
      __resetProjectIcons();
      render(frame("b", <Child tag="x" />));
      expect(icon("a")).toBe(free.toLowerCase());
    });

    it("the large column's row is named by what it shows", () => {
      window.localStorage.setItem(COLUMN_KEY, "252");
      render(frame("b", <Child tag="x" />));
      for (const mk of marks()) expect(mk.hasAttribute("aria-label")).toBe(false);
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
      expect(screen.queryByTestId("switch-ended-toggle")).toBeNull();
      expect(kinds()).toEqual(["a", "b", "e", "c"]);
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

    it("a click makes the column large with the ended ones unfolded and the focus on the first; only the size is stored", () => {
      allEnded();
      render(frame("b", <Child tag="x" />));
      act(() => ended().focus());
      const before = Object.keys(window.localStorage).sort();
      fireEvent.click(ended());
      expect(col()).toBe(LARGE);
      expect(ended().getAttribute("aria-expanded")).toBe("true");
      const group = screen.getByTestId("switch-ended");
      expect(group.querySelector("[data-folded]")).toBeNull();
      expect(document.activeElement).toBe(group.querySelector("[data-switch-row]"));
      expect((document.activeElement as HTMLElement).tabIndex).toBe(0);
      expect(Object.keys(window.localStorage).sort()).toEqual([...before, COLUMN_KEY, SWITCH_OPEN_KEY].sort());
      expect(screen.getByTestId("where").textContent).toBe("/terminals/b");
      // It was one wish: smaller they are folded again, and large once more they stay so and take no focus.
      act(() => handleOf().focus());
      fireEvent.click(handleOf());
      expect(kinds()).toEqual(["b", "|", "+4"]);
      fireEvent.click(handleOf());
      fireEvent.click(handleOf());
      expect(col()).toBe(LARGE);
      expect(ended().getAttribute("aria-expanded")).toBe("false");
      expect(document.activeElement).toBe(handleOf());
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
      // The column's one and the page's own (whether the terminal still has its room).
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

    it("the open terminal's mark is scrolled into view when its row arrives after the column", () => {
      layout("d");
      m.terms = { terms: [], isLoading: true, isError: false };
      const { rerender } = render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(0);
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
    });

    it("keeps the open mark in sight while the layout settles, until the reader scrolls the column", () => {
      const at = layout("d");
      const { rerender } = render(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(300));
      // More terminals arrive above it: the mark moved down, the column follows.
      at.farTop = 340;
      changeTerms();
      rerender(frame("d", <Child tag="x" />));
      expect(box().scrollTop).toBe(intoView(340));
      // The reader wheels the column: from here a change elsewhere must not pull it back.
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
    it("the focused mark that is opened keeps the focus and its place", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      const before = mark("c");
      act(() => before.focus());
      act(() => hold(["b", "c"]));
      rerender(frame("c", <Child tag="x" />));
      expect(mark("c")).toBe(before);
      expect(document.activeElement).toBe(before);
      expect(before.getAttribute("aria-current")).toBe("page");
    });

    it("with focus on the old open mark, focus moves to the newly open terminal's mark", () => {
      const { rerender } = render(frame("b", <Child tag="x" />));
      act(() => mark("b").focus());
      rerender(frame("a", <Child tag="x" />));
      expect(document.activeElement).toBe(mark("a"));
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
