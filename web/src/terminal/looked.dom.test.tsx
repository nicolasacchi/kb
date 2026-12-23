// @vitest-environment jsdom
// When a session counts as looked at, what is remembered of it, and what is new since.

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { coverPage } from "./coverPage";
import {
  LOOKED_KEY,
  MAX_LOOKED,
  __resetLooked,
  goToNewText,
  newSince,
  readMark,
  reportReader,
  sinceText,
  useLookedMark,
  useLooking,
  useVisit,
  watchLooking,
  writeMark,
  type Visit,
} from "./looked";

const T0 = 1_700_000_000_000;
const id = (n: number): string => `t-${String(n).padStart(12, "0")}`;

let focused = true;
let visibility: DocumentVisibilityState = "visible";
let stops: (() => void)[] = [];

/** The terminal is on the page. Returns what sets whether its screen stands at its last line. */
function watch(termId: string, sid: string): (atEnd: boolean) => void {
  let atEnd = true;
  const stop = watchLooking(termId, sid, () => atEnd);
  stops.push(stop);
  return (next) => {
    atEnd = next;
    // Any report makes every terminal look again, as the panel's own effect does.
    reportReader("nobody", null);
  };
}
const leavePage = (): void => {
  for (const stop of stops) stop();
  stops = [];
};
const at = (seconds: number): void => void vi.setSystemTime(T0 + seconds * 1000);
function windowFocus(on: boolean): void {
  focused = on;
  window.dispatchEvent(new Event(on ? "focus" : "blur"));
}
function tab(next: DocumentVisibilityState): void {
  visibility = next;
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  at(0);
  window.localStorage.clear();
  __resetLooked();
  focused = true;
  visibility = "visible";
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  document.body.innerHTML = '<div id="a" data-kb-pane="a"></div><div id="b" data-kb-pane="b"></div>';
});
afterEach(() => {
  leavePage();
  cleanup();
  document.body.replaceChildren();
  // The document's own one, on its prototype, is back.
  delete (document as unknown as Record<string, unknown>).visibilityState;
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("looking at a terminal", () => {
  it("the mark is the moment the looking ended, not the one it began", () => {
    watch("a", "s-a");
    expect(readMark("s-a")).toBeNull();
    at(60);
    leavePage();
    expect(readMark("s-a")).toEqual({ at: T0 + 60_000, turn: null });
  });

  it.each([
    ["the tab goes to the background", () => tab("hidden")],
    ["the window loses the keyboard", () => windowFocus(false)],
    ["the page goes away", () => void window.dispatchEvent(new Event("pagehide"))],
  ])("ends when %s, and time that passes then does not count", (_name, away) => {
    watch("a", "s-a");
    at(10);
    away();
    at(500);
    leavePage();
    expect(readMark("s-a")?.at).toBe(T0 + 10_000);
  });

  it.each([
    ["a hidden tab", () => void (visibility = "hidden")],
    ["a window without the keyboard", () => void (focused = false)],
  ])("%s looks at nothing", (_name, set) => {
    set();
    watch("a", "s-a");
    at(10);
    leavePage();
    expect(readMark("s-a")).toBeNull();
  });

  it("a terminal scrolled up into its history is not looked at", () => {
    const scroll = watch("a", "s-a");
    at(5);
    scroll(false);
    at(50);
    leavePage();
    expect(readMark("s-a")?.at).toBe(T0 + 5_000);
  });

  it("both panes of a page count; one under the other one's full screen does not, until the cover ends", () => {
    watch("a", "s-a");
    watch("b", "s-b");
    at(5);
    const uncover = coverPage(document.getElementById("a")!);
    at(50);
    expect(readMark("s-b")?.at).toBe(T0 + 5_000);
    expect(readMark("s-a")).toBeNull();
    uncover();
    at(70);
    leavePage();
    expect(readMark("s-a")?.at).toBe(T0 + 70_000);
    expect(readMark("s-b")?.at).toBe(T0 + 70_000);
  });

  it("an open conversation decides instead of the screen, and the mark names its newest turn", () => {
    watch("a", "s-a");
    reportReader("a", { atEnd: true, turn: id(4) });
    at(10);
    // A turn arrives below a reader who has scrolled up: not seen.
    reportReader("a", { atEnd: false, turn: id(5) });
    at(90);
    leavePage();
    expect(readMark("s-a")).toEqual({ at: T0 + 10_000, turn: id(4) });
    reportReader("a", null);
  });
});

describe("what is remembered", () => {
  it("is per session, survives a reload and holds no text", () => {
    writeMark("s-a", { at: T0, turn: id(1) });
    writeMark("s-b", { at: T0 + 1, turn: null });
    __resetLooked();
    expect(readMark("s-a")).toEqual({ at: T0, turn: id(1) });
    expect(readMark("s-b")).toEqual({ at: T0 + 1, turn: null });
    expect(readMark("s-c")).toBeNull();
    writeMark("s-a", { at: T0 + 2, turn: "what the operator typed" });
    __resetLooked();
    expect(readMark("s-a")).toEqual({ at: T0 + 2, turn: null });
  });

  it("is bounded: the session looked at longest ago goes first", () => {
    for (let i = 0; i < MAX_LOOKED; i += 1) writeMark(`s-${i}`, { at: T0 + i, turn: null });
    writeMark("s-0", { at: T0 + 1000, turn: null });
    writeMark("s-new", { at: T0 + 2000, turn: null });
    expect(JSON.parse(window.localStorage.getItem(LOOKED_KEY)!)).toHaveLength(MAX_LOOKED);
    expect(readMark("s-0")).not.toBeNull();
    expect(readMark("s-1")).toBeNull();
    expect(readMark("s-2")).not.toBeNull();
  });

  it("reads damaged storage as nothing", () => {
    window.localStorage.setItem(LOOKED_KEY, "{oops");
    expect(readMark("s-a")).toBeNull();
    window.localStorage.setItem(LOOKED_KEY, JSON.stringify([["s-a", "x", null], 3, ["s-b", T0, 7], ["bad id", T0, null]]));
    expect(readMark("s-a")).toBeNull();
    expect(readMark("bad id")).toBeNull();
    expect(readMark("s-b")).toEqual({ at: T0, turn: null });
  });
});

describe("a visit", () => {
  it("keeps the mark it began with; coming back begins the next one with the mark of the leaving", () => {
    writeMark("s-a", { at: T0 - 5000, turn: id(1) });
    const { result } = renderHook(() => ({ visit: useVisit("s-a"), mark: useLookedMark("s-a") }));
    expect(result.current.visit).toBeNull();
    act(() => void watch("a", "s-a"));
    expect(result.current.visit).toEqual({ from: { at: T0 - 5000, turn: id(1) }, start: T0 });
    at(10);
    act(() => windowFocus(false));
    expect(result.current.mark).toEqual({ at: T0 + 10_000, turn: null });
    expect(result.current.visit?.from).toEqual({ at: T0 - 5000, turn: id(1) });
    at(100);
    act(() => windowFocus(true));
    expect(result.current.visit).toEqual({ from: { at: T0 + 10_000, turn: null }, start: T0 + 100_000 });
  });

  it("one that never reached the end leaves the mark, so the next one begins with the same", () => {
    writeMark("s-a", { at: T0 - 5000, turn: null });
    reportReader("a", { atEnd: false, turn: id(3) });
    const { result } = renderHook(() => useVisit("s-a"));
    act(() => void watch("a", "s-a"));
    act(() => windowFocus(false));
    act(() => windowFocus(true));
    expect(result.current?.from).toEqual({ at: T0 - 5000, turn: null });
    reportReader("a", null);
  });

  it("the panel's hook follows the bound session only", () => {
    const { rerender, unmount } = renderHook(({ sid, end }: { sid: string | undefined; end: boolean }) => useLooking("a", sid, end), {
      initialProps: { sid: undefined as string | undefined, end: true },
    });
    at(5);
    rerender({ sid: "s-a", end: true });
    at(10);
    rerender({ sid: "s-a", end: false });
    expect(readMark("s-a")?.at).toBe(T0 + 10_000);
    at(20);
    unmount();
    expect(readMark("s-a")?.at).toBe(T0 + 10_000);
  });
});

it("each list says what it counts, one of it too", () => {
  expect(sinceText(4, "turn")).toBe("New since you looked: 4 turns");
  expect(sinceText(1, "prompt")).toBe("New since you looked: 1 prompt");
  expect(goToNewText({ id: id(1), count: 1, more: false }, "turn")).toBe("1 new turn since you looked. Go to the first");
  expect(goToNewText({ id: null, count: 1, more: true }, "prompt")).toBe("1+ new prompts since you looked. Go to the first");
});

describe("newSince", () => {
  const turn = (n: number, seconds: number | null) => ({ id: id(n), ts: seconds === null ? null : new Date(T0 + seconds * 1000).toISOString() });
  const visit = (from: Visit["from"], start = 1000): Visit => ({ from, start: T0 + start * 1000 });
  const mark = (seconds: number, n: number | null = null) => ({ at: T0 + seconds * 1000, turn: n === null ? null : id(n) });
  const turns = [turn(1, 10), turn(2, 20), turn(3, 30), turn(4, 40)];

  it("a first visit has nothing new, and neither has one after which nothing came", () => {
    expect(newSince(turns, null, false)).toBeNull();
    expect(newSince(turns, visit(null), false)).toBeNull();
    expect(newSince(turns, visit(mark(50)), false)).toBeNull();
    expect(newSince(turns, visit(mark(35, 4)), false)).toBeNull();
    expect(newSince([], visit(mark(5)), true)).toBeNull();
  });

  it("begins after the turn seen last, else with the first turn later than the look", () => {
    expect(newSince(turns, visit(mark(99, 2)), false)).toEqual({ id: id(3), count: 2, more: false });
    expect(newSince(turns, visit(mark(25)), false)).toEqual({ id: id(3), count: 2, more: false });
    // The seen turn is gone (a rewound session): by the time.
    expect(newSince(turns, visit(mark(35, 9)), false)).toEqual({ id: id(4), count: 1, more: false });
  });

  it("what comes during the visit is not counted", () => {
    expect(newSince(turns, visit(mark(15), 30), false)).toEqual({ id: id(2), count: 2, more: false });
    expect(newSince(turns, visit(mark(30, 3), 35), false)).toBeNull();
  });

  it("a turn without a time counts by its place", () => {
    expect(newSince([turn(1, null), turn(2, null), turn(3, null)], visit(mark(5, 1)), false)).toEqual({ id: id(2), count: 2, more: false });
  });

  it("with older turns not loaded the first new one is not known: no place, and a count that says so", () => {
    expect(newSince(turns, visit(mark(5)), true)).toEqual({ id: null, count: 4, more: true });
    expect(newSince(turns, visit(mark(5)), false)).toEqual({ id: id(1), count: 4, more: false });
    expect(newSince(turns, visit(mark(15)), true)).toEqual({ id: id(2), count: 3, more: false });
  });
});
