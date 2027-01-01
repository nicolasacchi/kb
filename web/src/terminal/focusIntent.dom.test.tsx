// @vitest-environment jsdom
//
// Which gestures give the keyboard to the terminal they open, and which leave the focus alone: the
// terminals column, the hub's row, the switcher and the page keys, over a page whose terminals are inputs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useParams } from "react-router-dom";

const m = vi.hoisted(() => ({ terms: [] as unknown[] }));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: false, isError: false }) }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("./enginePool", async () => ({ ...(await import("./hub/openTestKit")), prepareTerminal: () => {} }));
vi.mock("./useOpenTerminals", () => import("./hub/openTestKit"));
vi.mock("./starts/useTermStarts", () => ({ useTermStarts: () => {} }));
vi.mock("./pause/usePause", async (orig) => ({
  ...(await orig<typeof import("./pause/usePause")>()),
  usePauseActions: () => ({ pause: vi.fn() }),
}));
vi.mock("./peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }),
}));
vi.mock("./hub/HubRowActions", () => ({ HubRowActions: () => null }));

import { FOCUS_INTENT_MS, TYPING_REST_MS, askFocus, dropFocusIntent } from "./focusIntent";
import { LiveTerminal, MOUSE, tap } from "./focusTestKit";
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
const qc = new QueryClient();
const app = (path: string, ready: boolean) => (
  <QueryClientProvider client={qc}>
    <MemoryRouter initialEntries={[path]}>
      <Routes>
        <Route path="/terminals" element={<HubPage />} />
        <Route path="/terminals/:id" element={<TermPage ready={ready} />} />
      </Routes>
    </MemoryRouter>
  </QueryClientProvider>
);
/** The page at `path`. `live()` makes the terminal on it live. */
function open(path: string, ready = true): { live: () => void } {
  const r = render(app(path, ready));
  return { live: () => r.rerender(app(path, true)) };
}

const input = (id: string): HTMLElement => screen.getByTestId(`input-${id}`);
const entry = (kind: "switch-row" | "hub-row" | "kb-term-switcher-row", id: string): HTMLElement => {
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
  it("a click on a row of the small column", () => {
    open("/terminals/b");
    click(entry("switch-row", "c"));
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
    click(entry("switch-row", "b"));
    expect(document.activeElement).toBe(input("b"));
  });

  it("a terminal that is not live yet gets it when it is; until then its mark has the focus", () => {
    const page = open("/terminals/b", false);
    click(entry("switch-row", "c"));
    expect(document.activeElement).toBe(entry("switch-row", "c"));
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
    // Pressed with Shift, which is let go of first: Enter is still down.
    fireEvent.keyUp(input("a"), { key: "Shift" });
    fireEvent.keyDown(input("a"), { key: "Enter", repeat: true });
    fireEvent.keyDown(input("a"), { key: "Shift" });
    fireEvent.keyDown(input("a"), { key: "Enter", repeat: true });
    expect(typed).toEqual(["Shift"]);
    typed.length = 0;
    fireEvent.keyUp(input("a"), { key: "Enter" });
    fireEvent.keyDown(input("a"), { key: "x" });
    fireEvent.keyDown(input("a"), { key: "x", repeat: true });
    expect(typed).toEqual(["x", "x"]);
  });
});

describe("a terminal that does not take the keyboard yet", () => {
  it("what is typed after the click does nothing until then, neither here nor half in the terminal", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const page = open("/terminals/b", false);
    const heard: string[] = [];
    const note = (e: KeyboardEvent): void => void heard.push(e.key);
    window.addEventListener("keydown", note);
    try {
      const mark = entry("switch-row", "c");
      click(mark);
      for (const key of ["]", "2"]) fireEvent.keyDown(document.activeElement!, { key });
      page.live();
      expect(fireEvent.keyDown(document.activeElement!, { key: "Enter" })).toBe(false);
      expect(document.activeElement).toBe(entry("switch-row", "c"));
      act(() => void vi.advanceTimersByTime(TYPING_REST_MS));
      expect(document.activeElement).toBe(input("c"));
      expect(heard).toEqual([]);
      // A field is typed in as ever, and so is the page once nothing is waited for.
      act(() => askFocus("a"));
      act(() => screen.getByTestId("field").focus());
      expect(fireEvent.keyDown(document.activeElement!, { key: "x" })).toBe(true);
      act(() => screen.getByTestId("field").blur());
      act(() => void vi.advanceTimersByTime(FOCUS_INTENT_MS));
      fireEvent.keyDown(document.body, { key: "n" });
      expect(heard).toEqual(["x", "n"]);
    } finally {
      window.removeEventListener("keydown", note);
    }
  });

  it("a touch device with a keyboard of its own: from one terminal to the next it goes on", () => {
    coarse = true;
    const page = open("/terminals/b", false);
    act(() => input("b").focus());
    fireEvent.keyDown(input("b"), { key: "ArrowDown", code: "ArrowDown", altKey: true });
    page.live();
    expect((document.activeElement as HTMLElement).dataset.testid).toMatch(/^input-/);
  });
});

describe("a terminal that waits for a permission hears no key of the gesture that opens it", () => {
  /** Every key and text event that gets to a terminal's input, from now on. */
  const heard = (): string[] => {
    const seen: string[] = [];
    const note = (e: Event): void => {
      if ((e.target as HTMLElement).dataset?.testid?.startsWith("input-")) seen.push(`${e.type} ${(e as KeyboardEvent).key}`);
    };
    for (const type of ["keydown", "keypress", "beforeinput", "input"]) {
      document.addEventListener(type, note);
      cleanups.push(() => document.removeEventListener(type, note));
    }
    return seen;
  };
  const cleanups: Array<() => void> = [];
  afterEach(() => {
    for (const fn of cleanups.splice(0)) fn();
  });
  /** The key goes down and stays down, `mod` is let go of first, then the key. Each event goes where the focus is by then. */
  const hold = (key: string, code: string, mod: { name: string; init: KeyboardEventInit } | null): void => {
    const at = (): Element => document.activeElement!;
    fireEvent.keyDown(at(), { key, code, ...mod?.init });
    fireEvent.keyDown(at(), { key, code, repeat: true, ...mod?.init });
    if (mod !== null) fireEvent.keyUp(at(), { key: mod.name });
    fireEvent.keyDown(at(), { key, code, repeat: true });
    fireEvent.keyUp(at(), { key, code });
  };
  const ALT = { name: "Alt", init: { altKey: true } };

  it.each([
    ["Enter in the switcher", "Enter", "Enter", null],
    ["a digit in the switcher", "1", "Digit1", null],
    ["Alt+N", "n", "KeyN", ALT],
    ["Alt+Up", "ArrowUp", "ArrowUp", ALT],
  ] as const)("%s", (_name, key, code, mod) => {
    // "a" asks for a permission: the switcher offers it first, and it is the one before "b".
    m.terms = fixtureTerms().filter((t) => t.id === "a" || t.id === "b");
    open("/terminals/b");
    if (mod === null) fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    else act(() => input("b").focus());
    const seen = heard();
    hold(key, code, mod);
    expect(document.activeElement).toBe(input("a"));
    expect(seen).toEqual([]);
    // The next key is the operator's answer.
    fireEvent.keyDown(input("a"), { key: "1" });
    expect(seen).toEqual(["keydown 1"]);
  });
});

describe("the focus stays where it is", () => {
  it("a page nobody opened by a gesture (a reload, a deep link)", () => {
    open("/terminals/b", false).live();
    expect(document.activeElement).toBe(document.body);
  });

  it("Enter on a mark: the focus is on the open terminal's mark", () => {
    open("/terminals/b");
    enter(entry("switch-row", "c"));
    expect(document.activeElement).toBe(entry("switch-row", "c"));
    expect(entry("switch-row", "c").getAttribute("aria-current")).toBe("page");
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

  it("the page keys, also after Enter on a mark whose terminal was not live yet", () => {
    const page = open("/terminals/b", false);
    enter(entry("switch-row", "a"));
    fireEvent.keyDown(document.activeElement!, { key: "]" });
    expect(screen.queryByTestId("input-a")).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "[" });
    page.live();
    expect(document.activeElement).toBe(entry("switch-row", "a"));
  });

  it("Alt+Down from the column", () => {
    open("/terminals/b");
    act(() => entry("switch-row", "b").focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown", code: "ArrowDown", altKey: true });
    expect(screen.queryByTestId("input-b")).toBeNull();
    expect(document.activeElement).toBe(screen.getAllByTestId("switch-row").find((e) => e.getAttribute("aria-current") === "page"));
  });

  it.each([
    ["Ctrl", { ctrlKey: true }],
    ["Cmd", { metaKey: true }],
    ["Shift", { shiftKey: true }],
    ["the middle button", { button: 1 }],
  ])("a click with %s opens elsewhere", (_name, init) => {
    open("/terminals/b");
    // The mark of the terminal on screen: a request would be taken at once.
    const mark = entry("switch-row", "b");
    click(mark, init);
    expect(document.activeElement).toBe(mark);
  });

  it("a finger's tap, and every gesture on a touch device", () => {
    open("/terminals/b");
    const mark = entry("switch-row", "b");
    act(() => mark.focus());
    tap(mark);
    expect(document.activeElement).toBe(mark);
    coarse = true;
    click(mark);
    expect(document.activeElement).toBe(mark);
    act(() => askFocus("b"));
    expect(document.activeElement).toBe(mark);
  });

  it("the operator has gone into a field, or to another mark, before the terminal was live", () => {
    const page = open("/terminals/b", false);
    click(entry("switch-row", "c"));
    act(() => screen.getByTestId("field").focus());
    page.live();
    expect(document.activeElement).toBe(screen.getByTestId("field"));
    // The request is spent: leaving the field later does not bring it back.
    act(() => screen.getByTestId("field").blur());
    page.live();
    expect(document.activeElement).toBe(document.body);
    cleanup();

    const again = open("/terminals/b", false);
    click(entry("switch-row", "c"));
    act(() => entry("switch-row", "a").focus());
    again.live();
    expect(document.activeElement).toBe(entry("switch-row", "a"));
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

  it("the operator types in a field by the time the launch is done, and the field goes with its page", () => {
    const { rerender } = render(<input data-testid="field" />);
    act(() => screen.getByTestId("field").focus());
    act(() => askFocus("a", { from: document.createElement("button"), touch: false }));
    rerender(<p />);
    expect(document.activeElement).toBe(document.body);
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
