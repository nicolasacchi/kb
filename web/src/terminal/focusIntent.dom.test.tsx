// @vitest-environment jsdom
//
// Which gestures give the keyboard to the terminal they open, and which leave the focus alone: the
// terminals column, the hub's row, the switcher and the page keys, over a page whose terminals are inputs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useParams } from "react-router-dom";

const m = vi.hoisted(() => ({ terms: [] as unknown[] }));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: false, isError: false }) }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("./enginePool", async () => ({ ...(await import("./hub/openTestKit")), prepareTerminal: () => {} }));
vi.mock("./useOpenTerminals", () => import("./hub/openTestKit"));
vi.mock("./peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }),
}));
vi.mock("./hub/HubRowActions", () => ({ HubRowActions: () => null }));

import { FOCUS_INTENT_MS, askFocus, dropFocusIntent } from "./focusIntent";
import { LiveTerminal, MOUSE } from "./focusTestKit";
import { HubFrame } from "./hub/HubFrame";
import { HubItem } from "./hub/HubItem";
import { SWITCH_OPEN_KEY } from "./hub/switchModel";
import { fixtureTerms, ordered } from "./hub/switchTestKit";
import TermSwitcher from "./switcher/TermSwitcher";

let coarse = false;

function TermPage({ ready }: { ready: boolean }) {
  const { id = "" } = useParams();
  return (
    <HubFrame termId={id}>
      <div key={id}>
        <TermSwitcher currentId={id} />
        <LiveTerminal id={id} ready={ready} />
        <input data-testid="field" />
      </div>
    </HubFrame>
  );
}
function HubPage() {
  return (
    <ul>
      {ordered(fixtureTerms()).map((row) => (
        <HubItem key={row.term.id} row={row} now={1_000_000_000_000} phone={false} onBusy={() => {}} />
      ))}
    </ul>
  );
}
const app = (path: string, ready: boolean) => (
  <MemoryRouter initialEntries={[path]}>
    <Routes>
      <Route path="/terminals" element={<HubPage />} />
      <Route path="/terminals/:id" element={<TermPage ready={ready} />} />
    </Routes>
  </MemoryRouter>
);
/** The page at `path`. `live()` makes the terminal on it live. */
function open(path: string, ready = true): { live: () => void } {
  const r = render(app(path, ready));
  return { live: () => r.rerender(app(path, true)) };
}

const input = (id: string): HTMLElement => screen.getByTestId(`input-${id}`);
const entry = (kind: "hub-rail-mark" | "switch-row" | "hub-row" | "kb-term-switcher-row", id: string): HTMLElement => {
  const el = screen.getAllByTestId(kind).find((e) => e.getAttribute("data-term") === id);
  if (!el) throw new Error(`no ${kind} for ${id}`);
  return el;
};
/** A press puts the focus on a link; then the click lands. */
function click(el: HTMLElement, init: MouseEventInit = {}): void {
  act(() => el.focus());
  fireEvent.click(el, { ...MOUSE, ...init });
}
/** Enter on a focused link: a click with no press. */
function enter(el: HTMLElement): void {
  act(() => el.focus());
  fireEvent.click(el, { detail: 0 });
}

beforeEach(() => {
  coarse = false;
  m.terms = fixtureTerms();
  window.localStorage.clear();
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q === "(pointer: coarse)" && coarse,
    media: q,
    addEventListener() {},
    removeEventListener() {},
  }));
});
afterEach(() => {
  cleanup();
  dropFocusIntent();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the keyboard goes into the terminal", () => {
  it("a click on a mark of the rail", () => {
    open("/terminals/b");
    click(entry("hub-rail-mark", "c"));
    expect(document.activeElement).toBe(input("c"));
  });

  it("a click on a row of the list", () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    open("/terminals/b");
    click(entry("switch-row", "c"));
    expect(document.activeElement).toBe(input("c"));
  });

  it("a click on a row of the Terminals page", () => {
    open("/terminals");
    click(entry("hub-row", "c"));
    expect(document.activeElement).toBe(input("c"));
  });

  it("a click on the mark of the terminal on screen", () => {
    open("/terminals/b");
    click(entry("hub-rail-mark", "b"));
    expect(document.activeElement).toBe(input("b"));
  });

  it("a terminal that is not live yet gets it when it is; until then its mark has the focus", () => {
    const page = open("/terminals/b", false);
    click(entry("hub-rail-mark", "c"));
    expect(document.activeElement).toBe(entry("hub-rail-mark", "c"));
    page.live();
    expect(document.activeElement).toBe(input("c"));
  });

  it("the switcher: a row clicked, or chosen with Enter, also the terminal on screen", () => {
    open("/terminals/b");
    fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    fireEvent.click(entry("kb-term-switcher-row", "c"), MOUSE);
    expect(document.activeElement).toBe(input("c"));

    fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
    const opened = document.activeElement as HTMLElement;
    expect(opened.dataset.testid).toMatch(/^input-/);
    expect(opened.dataset.testid).not.toBe("input-c");

    const id = opened.dataset.testid!.replace("input-", "");
    fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    fireEvent.click(entry("kb-term-switcher-row", id), MOUSE);
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(input(id));
  });

  it("Alt+Down typed in a terminal keeps it in the terminal that opens", () => {
    open("/terminals/b");
    act(() => input("b").focus());
    fireEvent.keyDown(input("b"), { key: "ArrowDown", code: "ArrowDown", altKey: true });
    expect(screen.queryByTestId("input-b")).toBeNull();
    expect((document.activeElement as HTMLElement).dataset.testid).toMatch(/^input-/);
  });

  it("only the terminal it was asked for, when two are on the page", () => {
    render(
      <>
        <LiveTerminal id="a" />
        <LiveTerminal id="b" />
      </>,
    );
    act(() => askFocus("b"));
    expect(document.activeElement).toBe(input("b"));
    act(() => askFocus("a"));
    expect(document.activeElement).toBe(input("a"));
  });

  it("the key that opened it, still held, is not typed into it; the next key is", () => {
    render(<LiveTerminal id="a" />);
    const typed: string[] = [];
    input("a").addEventListener("keydown", (e) => typed.push((e as KeyboardEvent).key));
    act(() => askFocus("a"));
    fireEvent.keyDown(input("a"), { key: "Enter", repeat: true });
    fireEvent.keyDown(input("a"), { key: "Enter", repeat: true });
    expect(typed).toEqual([]);
    fireEvent.keyUp(input("a"), { key: "Enter" });
    fireEvent.keyDown(input("a"), { key: "x" });
    fireEvent.keyDown(input("a"), { key: "x", repeat: true });
    expect(typed).toEqual(["x", "x"]);
  });
});

describe("the focus stays where it is", () => {
  it("a page nobody opened by a gesture (a reload, a deep link)", () => {
    open("/terminals/b", false).live();
    expect(document.activeElement).toBe(document.body);
  });

  it("Enter on a mark: the focus is on the open terminal's mark", () => {
    open("/terminals/b");
    enter(entry("hub-rail-mark", "c"));
    expect(document.activeElement).toBe(entry("hub-rail-mark", "c"));
    expect(entry("hub-rail-mark", "c").getAttribute("aria-current")).toBe("page");
  });

  it("Enter on a row of the list, or of the Terminals page: on the open terminal's entry in the column", async () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
    open("/terminals/b");
    enter(entry("switch-row", "c"));
    expect(document.activeElement).toBe(entry("switch-row", "c"));
    cleanup();
    open("/terminals");
    enter(entry("hub-row", "c"));
    await act(async () => {});
    expect(document.activeElement).toBe(entry("switch-row", "c"));
  });

  it("the page keys, also right after a click whose terminal was not live yet", () => {
    const page = open("/terminals/b", false);
    click(entry("hub-rail-mark", "a"));
    fireEvent.keyDown(document.activeElement!, { key: "]" });
    expect(screen.queryByTestId("input-a")).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "[" });
    page.live();
    expect(document.activeElement).toBe(entry("hub-rail-mark", "a"));
  });

  it("Alt+Down from the column", () => {
    open("/terminals/b");
    act(() => entry("hub-rail-mark", "b").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown", code: "ArrowDown", altKey: true });
    expect(screen.queryByTestId("input-b")).toBeNull();
    expect(document.activeElement).toBe(screen.getAllByTestId("hub-rail-mark").find((e) => e.getAttribute("aria-current") === "page"));
  });

  it.each([
    ["Ctrl", { ctrlKey: true }],
    ["Cmd", { metaKey: true }],
    ["Shift", { shiftKey: true }],
    ["the middle button", { button: 1 }],
  ])("a click with %s opens elsewhere", (_name, init) => {
    open("/terminals/b");
    // The mark of the terminal on screen: a request would be taken at once.
    const mark = entry("hub-rail-mark", "b");
    click(mark, init);
    expect(document.activeElement).toBe(mark);
  });

  it("a finger's tap, and every gesture on a touch device", () => {
    open("/terminals/b");
    const mark = entry("hub-rail-mark", "b");
    act(() => mark.focus());
    const tap = createEvent.click(mark, MOUSE);
    Object.defineProperty(tap, "pointerType", { value: "touch" });
    fireEvent(mark, tap);
    expect(document.activeElement).toBe(mark);
    coarse = true;
    click(mark);
    expect(document.activeElement).toBe(mark);
    act(() => askFocus("b"));
    expect(document.activeElement).toBe(mark);
  });

  it("the operator has gone into a field, or to another mark, before the terminal was live", () => {
    const page = open("/terminals/b", false);
    click(entry("hub-rail-mark", "c"));
    act(() => screen.getByTestId("field").focus());
    page.live();
    expect(document.activeElement).toBe(screen.getByTestId("field"));
    // The request is spent: leaving the field later does not bring it back.
    act(() => screen.getByTestId("field").blur());
    page.live();
    expect(document.activeElement).toBe(document.body);
    cleanup();

    const again = open("/terminals/b", false);
    click(entry("hub-rail-mark", "c"));
    act(() => entry("hub-rail-mark", "a").focus());
    again.live();
    expect(document.activeElement).toBe(entry("hub-rail-mark", "a"));
  });

  it("Back or Forward before the terminal was live", () => {
    render(<LiveTerminal id="b" />);
    act(() => askFocus("a"));
    act(() => void window.dispatchEvent(new PopStateEvent("popstate")));
    render(<LiveTerminal id="a" />);
    expect(document.activeElement).toBe(document.body);
  });

  it("another terminal was opened meanwhile", () => {
    act(() => askFocus("a"));
    act(() => askFocus("b"));
    render(<LiveTerminal id="a" />);
    expect(document.activeElement).toBe(document.body);
  });

  it("a terminal that took longer than a few seconds", () => {
    vi.useFakeTimers();
    act(() => askFocus("a"));
    act(() => askFocus("b"));
    vi.advanceTimersByTime(FOCUS_INTENT_MS - 1);
    render(<LiveTerminal id="b" />);
    expect(document.activeElement).toBe(input("b"));
    act(() => input("b").blur());
    act(() => askFocus("a"));
    vi.advanceTimersByTime(FOCUS_INTENT_MS);
    render(<LiveTerminal id="a" />);
    expect(document.activeElement).toBe(document.body);
  });

  it("a request is taken once", () => {
    const r = render(<LiveTerminal id="a" />);
    act(() => askFocus("a"));
    act(() => input("a").blur());
    r.rerender(<LiveTerminal id="a" ready={false} />);
    r.rerender(<LiveTerminal id="a" ready />);
    expect(document.activeElement).toBe(document.body);
  });
});
