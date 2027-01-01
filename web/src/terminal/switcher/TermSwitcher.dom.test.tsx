// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { BrowserRouter, MemoryRouter, Route, Routes, useLocation, useNavigate, useNavigationType } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import { __resetMarks, setMarks } from "../notify/attention";
import { setLabel } from "../hub/termPrefs";

const m = vi.hoisted(() => ({
  admitted: true as boolean | null,
  terms: [] as unknown[],
  live: [] as unknown[],
  isLoading: false,
  isError: false,
}));
type PeekOpts = { disabled?: boolean; side?: string } | undefined;
const x = vi.hoisted(() => ({
  prepare: vi.fn(),
  peekArgs: [] as Array<[string | null, PeekOpts]>,
  peekEnter: vi.fn(),
  peekLeave: vi.fn(),
}));
// The peek card and the terminal pool are other units: only the wiring is under test here.
vi.mock("../enginePool", async () => ({ ...(await import("../hub/openTestKit")), prepareTerminal: x.prepare }));
vi.mock("../useOpenTerminals", () => import("../hub/openTestKit"));
vi.mock("../pause/usePause", () => ({ usePauseActions: () => ({ pause: vi.fn() }) }));
vi.mock("../peek", () => ({
  usePeekTrigger: (id: string | null, opts: PeekOpts) => {
    x.peekArgs.push([id, opts]);
    const on = opts?.disabled !== true;
    return {
      onPointerEnter: () => void (on && x.peekEnter(id, opts?.side)),
      onPointerLeave: () => void (on && x.peekLeave(id)),
      onFocus: () => {},
      onBlur: () => {},
    };
  },
}));
vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => (m.admitted === null ? null : { terminal_admitted: m.admitted }),
}));
vi.mock("../useTerms", () => ({
  useTerms: () => ({ terms: m.terms, isLoading: m.isLoading, isError: m.isError }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows: m.live, loading: false }),
}));

import { PaneContext, paneRole } from "../split/paneContext";
import { closedIds, hold, resetOpen, setLastShown } from "../hub/openTestKit";
import { FROM_HUB_STATE, hubDepth } from "../hub/termHub";
import { useSheetHistory } from "../phone/useSheetHistory";
import TermSwitcher, { switcherName } from "./TermSwitcher";

function term(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "claude",
    cwd: `/work/${id}`,
    started_unix: 1000,
    resume_sid: null,
    pane_pid: 1,
    cols: 80,
    rows: 24,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: null,
    state: null,
    blocked: false,
    ...o,
  };
}

function Where() {
  const nav = useNavigationType();
  const at = useLocation();
  return (
    <div data-testid="where" data-nav={nav} data-full={at.pathname + at.search}>
      {at.pathname}
    </div>
  );
}

function mount(currentId = "a", props: { iconOnly?: boolean; sheet?: boolean } = {}) {
  return render(
    <MemoryRouter initialEntries={[`/terminals/${currentId}`]}>
      <TermSwitcher currentId={currentId} {...props} />
      <textarea data-testid="pane" />
      <Routes>
        <Route path="*" element={<Where />} />
      </Routes>
    </MemoryRouter>,
  );
}

const where = () => screen.getByTestId("where").textContent;
const btn = () => screen.getByTestId("kb-term-switcher-btn");
/** The terminals of the list, without the actions under them. */
const options = (): HTMLElement[] => screen.getAllByRole("option").filter((o) => o.hasAttribute("data-term"));
const field = (): HTMLElement => screen.getByRole("combobox");
const rowOf = (id: string): HTMLElement => options().find((o) => o.getAttribute("data-term") === id)!;

function chord(code: string, o: KeyboardEventInit = {}, target: Element = document.body) {
  return fireEvent.keyDown(target, { key: code, code, altKey: true, ...o });
}

beforeEach(() => {
  m.admitted = true;
  m.isLoading = false;
  m.isError = false;
  m.live = [];
  window.localStorage.clear();
  x.prepare.mockReset();
  x.peekEnter.mockReset();
  x.peekLeave.mockReset();
  x.peekArgs = [];
  m.terms = [
    term("a", { cwd: "/work/p", started_unix: 10 }),
    term("b", { cwd: "/work/p", started_unix: 20 }),
    term("c", { cwd: "/work/q", started_unix: 30 }),
    term("x", { cwd: "/work/p", pane_dead: true }),
  ];
});
afterEach(async () => {
  cleanup();
  resetOpen();
  __resetMarks();
  // A sheet left open pops its history entry after unmount; let it land before the next test.
  await new Promise((r) => setTimeout(r, 10));
});

describe("TermSwitcher button", () => {
  it("renders nothing unless terminal-admitted", () => {
    m.admitted = false;
    const { container } = mount();
    expect(container.querySelector('[data-testid="kb-term-switcher"]')).toBeNull();
  });

  it("shows the live count (ended excluded) and no badge when nothing needs you", () => {
    mount();
    expect(screen.getByTestId("kb-term-switcher-count").textContent).toBe("3");
    expect(screen.queryByTestId("kb-term-switcher-needs")).toBeNull();
    expect(btn().getAttribute("aria-haspopup")).toBe("listbox");
  });

  it("a blocked sibling shows needs badge 1, and the button's name says it in words", () => {
    m.terms = [...m.terms, term("z", { blocked: true, cwd: "/work/q" })];
    mount();
    const badge = screen.getByTestId("kb-term-switcher-needs");
    expect(badge.textContent).toBe("1");
    // The digits are for the eye; the name carries both counts once.
    expect(badge.getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByRole("button", { name: "Terminals: 4 live, 1 needs you" })).toBe(btn());
  });

  it("the name counts the live terminals, and says need for more than one", () => {
    mount();
    expect(screen.getByRole("button", { name: "Terminals: 3 live" })).toBe(btn());
    expect(switcherName(5, 2)).toBe("Terminals: 5 live, 2 need you");
    expect(switcherName(0, 0)).toBe("Terminals: 0 live");
  });

  it("an open trigger names the list it controls", () => {
    mount();
    expect(btn().getAttribute("aria-controls")).toBeNull();
    fireEvent.click(btn());
    expect(btn().getAttribute("aria-controls")).toBe(screen.getByTestId("kb-term-switcher-pop").id);
    expect(screen.getByTestId("kb-term-switcher-pop").id).not.toBe("");
  });

  it("the badge counts tier-needs rows like the hub door (store asks marks do not badge)", () => {
    mount();
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    expect(screen.queryByTestId("kb-term-switcher-needs")).toBeNull();
  });
});

describe("TermSwitcher popover", () => {
  it("opens a listbox in place (not portalled) with groups, roles and mark text", () => {
    setMarks({
      c: { asks: true, finishedUnseen: false },
      b: { asks: false, finishedUnseen: true },
    });
    mount();
    fireEvent.click(btn());
    const pop = screen.getByTestId("kb-term-switcher-pop");
    expect(pop.closest('[data-testid="kb-term-switcher"]')).not.toBeNull();
    expect(btn().getAttribute("aria-expanded")).toBe("true");
    const list = screen.getByRole("listbox");
    const groups = screen.getAllByRole("group");
    expect(groups.map((g) => g.querySelector(".kb-term-switcher__group")!.textContent)).toEqual(["p", "q", "Actions"]);
    // The last one is not of terminals: `jump.dom.test.tsx`.
    expect(groups[2]).toBe(screen.getByTestId("kb-term-switcher-actions"));
    expect(options().map((o) => o.getAttribute("data-term"))).toEqual(["a", "b", "c"]);
    // The heading says the project, so the rows under it do not.
    for (const o of options()) expect(o.querySelector(".kb-term-switcher__meta")!.textContent).not.toMatch(/\u00b7 [pq]\b/);
    expect(list.getAttribute("aria-activedescendant")).toBeTruthy();
    const rowC = options().find((o) => o.getAttribute("data-term") === "c")!;
    const rowB = options().find((o) => o.getAttribute("data-term") === "b")!;
    expect(rowC.textContent).toContain("needs you");
    expect(rowB.textContent).toContain("finished");
    expect(rowC.getAttribute("data-mark")).toBe("asks");
    expect(rowB.getAttribute("data-mark")).toBe("finished");
    const rowA = options().find((o) => o.getAttribute("data-term") === "a")!;
    expect(rowA.getAttribute("aria-current")).toBe("true");
    // Selected is the row that Enter opens (c needs you), not the terminal on screen.
    expect(rowC.getAttribute("aria-selected")).toBe("true");
    expect(rowA.getAttribute("aria-selected")).toBe("false");
    expect(rowB.getAttribute("aria-selected")).toBe("false");
  });

  it("lists the terminals in the same place whichever is open and whoever needs him", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "b" ? term("b", { cwd: "/work/p", started_unix: 20, blocked: true }) : t));
    for (const cur of ["a", "b", "c"]) {
      hold([cur, "c", "b"]);
      mount(cur);
      fireEvent.click(btn());
      expect(options().map((o) => o.getAttribute("data-term")), cur).toEqual(["a", "b", "c"]);
      cleanup();
    }
  });

  it("clicking a row navigates to /terminals/<id> and closes", () => {
    mount();
    fireEvent.click(btn());
    const rowC = options().find((o) => o.getAttribute("data-term") === "c")!;
    fireEvent.click(rowC);
    expect(where()).toBe("/terminals/c");
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
  });

  it("arrow keys move the active descendant and Enter navigates", () => {
    mount();
    fireEvent.click(btn());
    const list = screen.getByRole("listbox");
    const first = list.getAttribute("aria-activedescendant");
    fireEvent.keyDown(list, { key: "ArrowDown" });
    const second = list.getAttribute("aria-activedescendant");
    expect(second).not.toBe(first);
    fireEvent.keyDown(list, { key: "Enter" });
    expect(where()).toBe("/terminals/c");
  });

  it("Escape closes and returns focus to the button", () => {
    mount();
    fireEvent.click(btn());
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
    expect(document.activeElement).toBe(btn());
  });

  it("TERMUI: the trigger carries the mark the title bar folds it by, and a folded trigger that cannot take focus hands it to the terminal", () => {
    mount();
    expect(btn().getAttribute("data-bar-verb")).toBe("terminals");
    // The terminal's own input, as the panel mounts it.
    const paneHost = document.createElement("div");
    paneHost.setAttribute("data-testid", "kb-terminal");
    const input = document.createElement("textarea");
    input.className = "xterm-helper-textarea";
    paneHost.appendChild(input);
    document.body.appendChild(paneHost);
    try {
      // The More menu's Terminals row presses the folded trigger: the same list opens.
      act(() => btn().click());
      expect(screen.getByRole("listbox")).toBeTruthy();
      // What a trigger that is not drawn does in a browser: focus() is a no-op.
      btn().focus = () => {};
      fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
      expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
      expect(document.activeElement).toBe(input);
    } finally {
      paneHost.remove();
    }
  });

  it("a folded trigger in a title bar gives the focus back to More, where its row is, not to the terminal", () => {
    render(
      <MemoryRouter initialEntries={["/terminals/a"]}>
        <div data-testid="kb-terminal">
          <div className="kb-term__bar">
            <TermSwitcher currentId="a" />
            <button type="button" data-testid="kb-term-more" />
          </div>
          <textarea className="xterm-helper-textarea" />
        </div>
      </MemoryRouter>,
    );
    act(() => btn().click());
    // What a trigger that is not drawn does in a browser: focus() is a no-op.
    btn().focus = () => {};
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("kb-term-more"));
  });

  it("an outside pointerdown closes it", () => {
    mount();
    fireEvent.click(btn());
    fireEvent.pointerDown(screen.getByTestId("pane"));
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
  });

  it("shows loading, error and empty captions", () => {
    m.terms = [];
    m.isLoading = true;
    const a = mount();
    fireEvent.click(btn());
    expect(screen.getByText("Loading terminals…")).toBeTruthy();
    a.unmount();
    m.isLoading = false;
    m.isError = true;
    const b = mount();
    fireEvent.click(btn());
    expect(screen.getByText("Cannot read the terminal list.")).toBeTruthy();
    b.unmount();
    m.isError = false;
    mount();
    fireEvent.click(btn());
    expect(screen.getByText("No running terminals.")).toBeTruthy();
  });

  it("with only the current terminal it says there is no other", () => {
    m.terms = [term("a")];
    mount();
    fireEvent.click(btn());
    expect(screen.getByText("No other terminals.")).toBeTruthy();
  });
});

describe("TERMUI: rows say what each terminal is doing", () => {
  beforeEach(() => {
    m.terms = [
      term("a", { cwd: "/work/p", started_unix: 10, session_id: "s-a" }),
      term("b", { cwd: "/work/p", started_unix: 20, session_id: "s-b", state: "working" }),
      term("c", { cwd: "/work/q", started_unix: 30, session_id: "s-c", blocked: true }),
      term("d", { cwd: "/work/q", started_unix: 40, session_id: "s-d", state: "stalled" }),
      term("e", { cwd: "/work/q", started_unix: 50 }),
    ];
    m.live = [
      { session_id: "s-a", state: "waiting", blocked: false, last_line: "All 42 tests pass." },
      { session_id: "s-b", state: "working", blocked: false, last_tool: "Bash" },
    ];
  });
  const doing = (id: string): string => rowOf(id).querySelector(".kb-term-switcher__doing")!.textContent ?? "";
  const lead = (id: string): string | null => rowOf(id).querySelector('.kb-term-switcher__lead [role="img"]')!.getAttribute("data-state");

  it("the line under the title is the run word, then the headline", () => {
    mount("a");
    fireEvent.click(btn());
    expect(doing("a")).toBe("idle \u00b7 All 42 tests pass.");
    expect(doing("b")).toBe("working \u00b7 Last tool started: Bash");
    // The row that needs you already says so in its attention mark: its line is the headline alone.
    expect(doing("c")).toBe("Waiting for you");
    expect(doing("d")).toBe("stalled \u00b7 Working, but quiet for a while");
    expect(doing("e")).toBe("starting \u00b7 Waiting for the session to report in");
    expect(rowOf("b").querySelector(".kb-term-switcher__run")!.textContent).toBe("working");
  });

  it("a headline that only repeats the state word is not said twice", () => {
    m.live = [];
    mount("a");
    fireEvent.click(btn());
    expect(doing("b")).toBe("working");
    expect(doing("a")).toBe("idle");
  });

  it("the lead mark is the run state, and needs you once the attention store says so", () => {
    mount("a");
    fireEvent.click(btn());
    expect(["a", "b", "c", "d", "e"].map(lead)).toEqual(["idle", "working", "needs", "stalled", "starting"]);
    act(() => setMarks({ b: { asks: true, finishedUnseen: false } }));
    expect(lead("b")).toBe("needs");
    expect(doing("b")).toBe("Last tool started: Bash");
  });

  it("a row that asks for you says \"needs you\" once: in its attention mark, not again in the line", () => {
    mount("a");
    fireEvent.click(btn());
    const c = rowOf("c");
    expect(c.getAttribute("data-mark")).toBe("asks");
    expect(c.querySelector(".kb-term-switcher__run")).toBeNull();
    expect(c.textContent!.match(/needs you/g)).toHaveLength(1);
    // A row that does not carry the mark keeps its word.
    expect(rowOf("d").querySelector(".kb-term-switcher__run")!.textContent).toBe("stalled");
  });

  it("the sheet's attention mark is a glyph, so its line keeps the word", () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    expect(rowOf("c").querySelector(".kb-attmark--asks")).not.toBeNull();
    expect(doing("c")).toBe("needs you \u00b7 Waiting for you");
  });

  it("a rename shows at once in the open list (prefs are live, no list change needed)", () => {
    mount("a");
    fireEvent.click(btn());
    act(() => setLabel("b", "build box"));
    expect(rowOf("b").querySelector(".kb-term-switcher__title")!.textContent).toBe("build box");
  });

  it("desktop: a tally of the live terminals by state sits above the list", () => {
    m.terms = [...m.terms, term("x", { cwd: "/work/p", pane_dead: true })];
    mount("a");
    fireEvent.click(btn());
    const tally = screen.getByTestId("kb-term-switcher-tally");
    const pop = screen.getByTestId("kb-term-switcher-pop");
    expect(pop.contains(tally)).toBe(true);
    expect(tally.compareDocumentPosition(screen.getByRole("listbox")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(tally.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("Live terminals by state");
    const count = (run: string): string | null => tally.querySelector(`.kb-chart__entry[data-run="${run}"] .kb-chart__count`)?.textContent ?? null;
    expect(["needs", "working", "stalled", "idle", "starting"].map(count)).toEqual(["1", "1", "1", "1", "1"]);
    // An ended terminal is not in the list, so it is not in the tally either.
    expect(count("ended")).toBeNull();
  });

  it("no tally in the phone sheet, and none over an empty list", async () => {
    const sheet = mount("a", { sheet: true });
    fireEvent.click(btn());
    expect(screen.getByRole("listbox")).toBeTruthy();
    expect(screen.queryByTestId("kb-term-switcher-tally")).toBeNull();
    sheet.unmount();
    await new Promise((r) => setTimeout(r, 10));
    m.terms = [];
    mount("a");
    fireEvent.click(btn());
    expect(screen.getByText("No running terminals.")).toBeTruthy();
    expect(screen.queryByTestId("kb-term-switcher-tally")).toBeNull();
  });
});

describe("TERMUI: the opening list keeps its tally in view", () => {
  let scrolled: Array<[string | null, unknown]> = [];
  beforeEach(() => {
    scrolled = [];
    // jsdom has no scrollIntoView: record which row asked for which scroll.
    Object.defineProperty(Element.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value(this: Element, arg: unknown) {
        scrolled.push([this.getAttribute("data-term"), arg]);
      },
    });
  });
  afterEach(() => {
    delete (Element.prototype as unknown as Record<string, unknown>).scrollIntoView;
  });

  it("focuses the search field without scrolling (a scroll would carry the list away)", () => {
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    mount("a");
    fireEvent.click(btn());
    expect(document.activeElement).toBe(field());
    const call = focus.mock.calls[focus.mock.contexts.indexOf(field())];
    expect(call).toEqual([{ preventScroll: true }]);
    focus.mockRestore();
  });

  it("brings the active row into view by the smallest scroll, on open and as the arrow keys walk", () => {
    mount("a");
    fireEvent.click(btn());
    expect(scrolled).toEqual([["b", { block: "nearest" }]]);
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown" });
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown" });
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Home" });
    expect(scrolled.map(([id]) => id)).toEqual(["b", "c", null, "a"]);
    expect(scrolled.every(([, arg]) => JSON.stringify(arg) === '{"block":"nearest"}')).toBe(true);
  });

  it("never scrolls because the active row changed by DATA: its terminal ending under a wheeled list moves nothing", () => {
    mount("a");
    fireEvent.click(btn());
    const list = screen.getByRole("listbox");
    const activeTerm = () => document.getElementById(list.getAttribute("aria-activedescendant")!)!.getAttribute("data-term");
    expect(activeTerm()).toBe("b");
    expect(scrolled).toHaveLength(1);
    // The reader has wheeled down the list; then the active row's terminal ends.
    m.terms = m.terms.map((t) => ((t as TermRow).id === "b" ? term("b", { cwd: "/work/p", started_unix: 20, pane_dead: true }) : t));
    act(() => setMarks({ c: { asks: false, finishedUnseen: true } }));
    // It keeps its row and stays the active one, and nothing was scrolled for it.
    expect(activeTerm()).toBe("b");
    expect(scrolled).toHaveLength(1);
    // A step of the arrow keys is the reader asking: that one scrolls.
    fireEvent.keyDown(list, { key: "ArrowDown" });
    expect(scrolled).toHaveLength(2);
    expect(scrolled[1]![0]).toBe(activeTerm());
    // And a later change by data still scrolls nothing.
    act(() => setMarks({}));
    expect(scrolled).toHaveLength(2);
  });

  it("asks for no scroll while the list is closed, and none again for a row that is already active", () => {
    mount("a");
    expect(scrolled).toEqual([]);
    fireEvent.click(btn());
    // A live change that keeps the same active row scrolls nothing.
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    expect(scrolled).toHaveLength(1);
  });
});

describe("TERMUI: a row's title follows its text's direction", () => {
  it("the title element is dir=auto, so a right-to-left name keeps its beginning", () => {
    mount("a");
    fireEvent.click(btn());
    for (const row of options()) {
      expect(row.querySelector(".kb-term-switcher__title")!.getAttribute("dir")).toBe("auto");
    }
  });
});

describe("TERMUI: peek and ticket wiring", () => {
  it("every row that is not the open terminal is a peek trigger placed to the left; the current row is not", () => {
    mount("a");
    fireEvent.click(btn());
    const last = (id: string): PeekOpts => x.peekArgs.filter(([i]) => i === id).pop()?.[1];
    expect(last("a")).toEqual({ disabled: true, side: "left" });
    expect(last("b")).toEqual({ disabled: false, side: "left" });
    expect(last("c")).toEqual({ disabled: false, side: "left" });
    fireEvent.pointerEnter(rowOf("b"), { pointerType: "mouse" });
    expect(x.peekEnter.mock.calls).toEqual([["b", "left"]]);
    fireEvent.pointerLeave(rowOf("b"), { pointerType: "mouse" });
    expect(x.peekLeave.mock.calls).toEqual([["b"]]);
    fireEvent.pointerEnter(rowOf("a"), { pointerType: "mouse" });
    expect(x.peekEnter).toHaveBeenCalledTimes(1);
  });

  it("the sheet's rows never ask for a peek card", () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    expect(x.peekArgs.length).toBeGreaterThan(0);
    expect(x.peekArgs.every(([, o]) => o?.disabled === true)).toBe(true);
  });

  // jsdom has no PointerEvent: a plain `pointerdown` Event carrying the pointer type, which is all React reads.
  const press = (el: Element, pointerType: string): void => {
    const e = new Event("pointerdown", { bubbles: true, cancelable: true });
    Object.defineProperty(e, "pointerType", { value: pointerType });
    fireEvent(el, e);
  };

  it("a mouse or pen press on another terminal's row asks for its ticket before the click; a press on the current row does not", () => {
    mount("a");
    fireEvent.click(btn());
    press(rowOf("c"), "mouse");
    expect(x.prepare.mock.calls).toEqual([["c"]]);
    expect(where()).toBe("/terminals/a");
    press(rowOf("b"), "pen");
    expect(x.prepare.mock.calls).toEqual([["c"], ["b"]]);
    press(rowOf("a"), "mouse");
    expect(x.prepare).toHaveBeenCalledTimes(2);
  });

  it("a touch press asks for nothing (it is how a scroll over the list starts); the tap that follows does", async () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    press(rowOf("c"), "touch");
    press(rowOf("b"), "touch");
    expect(x.prepare).not.toHaveBeenCalled();
    fireEvent.click(rowOf("c"));
    expect(x.prepare.mock.calls).toEqual([["c"]]);
    await waitFor(() => expect(where()).toBe("/terminals/c"));
  });

  it("Enter and Space on the active row ask for the ticket just before navigating", () => {
    for (const key of ["Enter", " "]) {
      const at: Array<string | null> = [];
      x.prepare.mockReset();
      x.prepare.mockImplementation(() => void at.push(where()));
      const r = mount("a");
      fireEvent.click(btn());
      fireEvent.keyDown(screen.getByRole("listbox"), { key });
      expect(x.prepare.mock.calls, key).toEqual([["b"]]);
      // Asked while the page was still on the old terminal, then the switch happened.
      expect(at).toEqual(["/terminals/a"]);
      expect(where()).toBe("/terminals/b");
      r.unmount();
    }
  });

  it("an Alt chord asks for the next terminal's ticket too", () => {
    mount("a");
    chord("ArrowDown");
    expect(x.prepare.mock.calls).toEqual([["b"]]);
    expect(where()).toBe("/terminals/b");
  });
});

describe("TermSwitcher active row", () => {
  it("starts on the first needs row, not merely the first non-current row", () => {
    m.terms = [...m.terms, term("z", { blocked: true, cwd: "/work/q", started_unix: 5 })];
    mount("a");
    fireEvent.click(btn());
    const active = screen.getByRole("listbox").getAttribute("aria-activedescendant");
    expect(document.getElementById(active!)!.getAttribute("data-term")).toBe("z");
  });

  it("a change of state while open never moves Enter onto another terminal", () => {
    mount("a");
    fireEvent.click(btn());
    const list = screen.getByRole("listbox");
    const activeTerm = () => document.getElementById(list.getAttribute("aria-activedescendant")!)!.getAttribute("data-term");
    expect(activeTerm()).toBe("b");
    // c becomes blocked.
    m.terms = m.terms.map((t) => ((t as TermRow).id === "c" ? term("c", { cwd: "/work/q", started_unix: 30, blocked: true }) : t));
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    expect(activeTerm()).toBe("b");
    fireEvent.keyDown(list, { key: "Enter" });
    expect(where()).toBe("/terminals/b");
  });

  it("Tab closes the popover", () => {
    mount();
    fireEvent.click(btn());
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Tab" });
    expect(screen.queryByTestId("kb-term-switcher-pop")).toBeNull();
  });
});

describe("a second terminal beside this one", () => {
  const full = (): string => screen.getByTestId("where").dataset.full!;

  it("Shift+Enter, Shift with a click and the row's mark open it beside; Enter and a click open it here", () => {
    const ways: Array<[() => void, string]> = [
      [() => fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter", shiftKey: true }), "/terminals/a?beside=b"],
      [() => fireEvent.click(rowOf("c"), { shiftKey: true }), "/terminals/a?beside=c"],
      [() => fireEvent.click(rowOf("c").querySelector('[data-testid="kb-term-switcher-beside"]')!), "/terminals/a?beside=c"],
      [() => fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" }), "/terminals/b"],
      [() => fireEvent.click(rowOf("c")), "/terminals/c"],
    ];
    for (const [act_, to] of ways) {
      mount("a");
      fireEvent.click(btn());
      act_();
      expect(full()).toBe(to);
      cleanup();
    }
  });

  it("the phone's sheet offers nothing of it", () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    expect(screen.queryByTestId("kb-term-switcher-beside")).toBeNull();
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter", shiftKey: true });
    expect(full()).not.toContain("beside");
  });

  it("the chords are the active pane's: a switcher in the other pane leaves them alone", () => {
    render(
      <MemoryRouter initialEntries={["/terminals/a"]}>
        <PaneContext.Provider value={paneRole(false, false)}>
          <TermSwitcher currentId="a" />
        </PaneContext.Provider>
        <Routes>
          <Route path="*" element={<Where />} />
        </Routes>
      </MemoryRouter>,
    );
    expect(chord("ArrowDown")).toBe(true);
    expect(where()).toBe("/terminals/a");
  });
});

describe("TermSwitcher Alt chords", () => {
  it("ignores key-repeat but still swallows it so the pane sees nothing", () => {
    mount("a");
    const pane = screen.getByTestId("pane");
    const seen: string[] = [];
    pane.addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
    chord("ArrowDown", { repeat: true }, pane);
    expect(where()).toBe("/terminals/a");
    expect(seen).toEqual([]);
  });

  it("with no target (single terminal, or no needs row) the chord passes through to the pane", () => {
    mount("a"); // nobody needs you
    const pane = screen.getByTestId("pane");
    const seen: string[] = [];
    pane.addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
    chord("KeyN", {}, pane);
    expect(seen).toEqual(["KeyN"]);
  });

  it("Alt+ArrowDown / Alt+ArrowUp step through the flat list, wrapping", () => {
    mount("a"); // a, b, c
    chord("ArrowDown");
    expect(where()).toBe("/terminals/b");
  });

  it("Alt+ArrowUp steps back", () => {
    mount("a");
    chord("ArrowUp");
    expect(where()).toBe("/terminals/c");
  });

  it("Alt+N goes to the next needs-you terminal", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "c" ? term("c", { cwd: "/work/q", blocked: true }) : t));
    mount("a");
    chord("KeyN");
    expect(where()).toBe("/terminals/c");
  });

  describe("Alt+Shift with the arrows: the open terminals only", () => {
    it("steps in the order of the list, not of opening, and wraps, prepares the terminal, and the pane never sees the key", () => {
      hold(["b", "a", "c"]);
      const seen: string[] = [];
      const go = (from: string, code: string): string | null => {
        const r = mount(from);
        const pane = screen.getByTestId("pane");
        pane.addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
        pane.focus();
        chord(code, { shiftKey: true }, pane);
        const at = where();
        r.unmount();
        return at;
      };
      expect(go("a", "ArrowDown")).toBe("/terminals/b");
      expect(go("b", "ArrowDown")).toBe("/terminals/c");
      expect(go("a", "ArrowUp")).toBe("/terminals/c");
      expect(go("c", "ArrowUp")).toBe("/terminals/b");
      expect(seen).toEqual([]);
      expect(x.prepare.mock.calls).toEqual([["b"], ["c"], ["c"], ["b"]]);
    });

    it("from a terminal that is not held it starts at an end of the open ones", () => {
      hold(["b", "c"]);
      mount("a");
      chord("ArrowUp", { shiftKey: true });
      expect(where()).toBe("/terminals/c");
    });

    it("with no other open terminal the key is the program's; a repeat is swallowed without a switch", () => {
      hold(["a"]);
      const r = mount("a");
      const seen: string[] = [];
      const listen = (): void =>
        screen.getByTestId("pane").addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
      listen();
      chord("ArrowDown", { shiftKey: true }, screen.getByTestId("pane"));
      expect(seen).toEqual(["ArrowDown"]);
      r.unmount();
      hold(["a", "b"]);
      mount("a");
      listen();
      chord("ArrowDown", { shiftKey: true, repeat: true }, screen.getByTestId("pane"));
      expect(seen).toEqual(["ArrowDown"]);
      expect(where()).toBe("/terminals/a");
    });

    it("the plain Alt chords keep their walk over every live terminal, held or not", () => {
      hold(["a", "b"]);
      mount("b");
      chord("ArrowDown");
      expect(where()).toBe("/terminals/c");
    });
  });

  it("plain, Ctrl+Alt and Alt+Shift (nothing held) keys do not navigate", () => {
    mount("a");
    fireEvent.keyDown(document.body, { key: "ArrowDown", code: "ArrowDown" });
    chord("ArrowDown", { ctrlKey: true });
    chord("ArrowDown", { shiftKey: true });
    chord("KeyN", { metaKey: true });
    expect(where()).toBe("/terminals/a");
  });

  it("a matched chord never reaches a pane listener; an unmatched key does", () => {
    mount("a");
    const pane = screen.getByTestId("pane");
    const seen: string[] = [];
    pane.addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
    const notPrevented = chord("ArrowDown", {}, pane);
    expect(notPrevented).toBe(false); // preventDefault was called
    fireEvent.keyDown(pane, { key: "n", code: "KeyN" });
    expect(seen).toEqual(["KeyN"]);
  });

  it("removes its window listener on unmount", () => {
    const add = vi.spyOn(window, "addEventListener");
    const rm = vi.spyOn(window, "removeEventListener");
    const r = mount("a");
    expect(add.mock.calls.some((c) => c[0] === "keydown" && c[2] === true)).toBe(true);
    r.unmount();
    expect(rm.mock.calls.some((c) => c[0] === "keydown" && c[2] === true)).toBe(true);
    const pane = document.createElement("textarea");
    document.body.appendChild(pane);
    const seen: string[] = [];
    pane.addEventListener("keydown", (e) => seen.push((e as KeyboardEvent).code));
    chord("ArrowDown", {}, pane);
    expect(seen).toEqual(["ArrowDown"]);
    pane.remove();
    add.mockRestore();
    rm.mockRestore();
  });

  it("registers no listener when the caller is not admitted", () => {
    m.admitted = false;
    const add = vi.spyOn(window, "addEventListener");
    mount("a");
    expect(add.mock.calls.some((c) => c[0] === "keydown")).toBe(false);
    add.mockRestore();
  });
});

// PHUIHUB: the opt-in phone props. Defaults are the desktop switcher, byte for byte.
describe("TermSwitcher iconOnly and sheet (PHUIHUB)", () => {
  it("default props: the text trigger, a popover, no modifier classes", () => {
    const { container } = mount();
    const root = screen.getByTestId("kb-term-switcher");
    expect(root.className).toBe("kb-term-switcher");
    expect(btn().className).toBe("kb-term__btn kb-term-switcher__btn");
    expect(btn().textContent).toBe("Terminals 3");
    fireEvent.click(btn());
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    expect(screen.getByTestId("kb-term-switcher-pop").className).toBe("kb-term-switcher__pop");
    // DK-HUB: the desktop popover rows lead with the same StateMark the sheet uses.
    expect(container.querySelectorAll(".kb-term-switcher__lead .kb-statemark").length).toBe(
      container.querySelectorAll('[data-testid="kb-term-switcher-row"]').length,
    );
    expect(container.querySelectorAll(".kb-term-switcher__lead").length).toBeGreaterThan(0);
  });

  it("explicit false props equal the defaults", () => {
    const a = mount("a");
    const plain = a.container.innerHTML;
    a.unmount();
    const b = mount("a", { iconOnly: false, sheet: false });
    expect(b.container.innerHTML).toBe(plain);
  });

  it("iconOnly: a labelled 44 px icon button with the count badge and the same test ids", () => {
    m.terms = [...m.terms, term("z", { blocked: true, cwd: "/work/q" })];
    mount("a", { iconOnly: true });
    expect(btn().getAttribute("aria-label")).toBe("Terminals: 4 live, 1 needs you");
    expect(btn().classList.contains("kb-term-switcher__btn--icon")).toBe(true);
    expect(btn().querySelector("svg")).not.toBeNull();
    expect(btn().textContent).not.toContain("Terminals");
    const count = screen.getByTestId("kb-term-switcher-count");
    expect(count.textContent).toBe("4");
    // The warn variant when any terminal needs you; the needs element keeps its id.
    expect(count.classList.contains("is-needs")).toBe(true);
    expect(screen.getByTestId("kb-term-switcher-needs").textContent).toBe("1");
  });

  it("iconOnly without needs: a plain count badge and no needs element", () => {
    mount("a", { iconOnly: true });
    expect(screen.getByTestId("kb-term-switcher-count").classList.contains("is-needs")).toBe(false);
    expect(screen.queryByTestId("kb-term-switcher-needs")).toBeNull();
  });

  it("sheet: the list opens in a bottom Sheet, not a popover, with the phone class", () => {
    mount("a", { sheet: true });
    expect(screen.getByTestId("kb-term-switcher").className).toContain("kb-term-switcher--sheet");
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    fireEvent.click(btn());
    const panel = document.querySelector("[data-kb-sheet]") as HTMLElement;
    expect(panel).not.toBeNull();
    expect(panel.id).toBe("kb-term-switcher-sheet");
    expect(document.querySelector(".kb-term-switcher__pop")).toBeNull();
    expect(panel.contains(screen.getByRole("listbox"))).toBe(true);
    expect(btn().getAttribute("aria-haspopup")).toBe("dialog");
  });

  it("sheet: rows carry a leading StateMark, the harness line and the current row a check", () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    const rows = options();
    expect(rows.length).toBe(3);
    for (const r of rows) expect(r.querySelector(".kb-term-switcher__lead .kb-statemark")).not.toBeNull();
    const cur = rows.find((r) => r.getAttribute("data-term") === "a")!;
    expect(cur.querySelector(".kb-term-switcher__check")).not.toBeNull();
    expect(rows.find((r) => r.getAttribute("data-term") === "b")!.querySelector(".kb-term-switcher__check")).toBeNull();
    expect(cur.querySelector(".kb-term-switcher__meta")!.textContent).toContain("claude");
  });

  it("sheet: a Needs you group comes first and uses AttentionMark, not the desktop text mark", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "c" ? term("c", { cwd: "/work/q", started_unix: 30, blocked: true }) : t));
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    mount("a", { sheet: true });
    fireEvent.click(btn());
    const groups = screen.getAllByRole("group");
    expect(groups[0].textContent?.startsWith("Needs you")).toBe(true);
    expect(options().map((o) => o.getAttribute("data-term"))).toEqual(["c", "b", "a"]);
    const c = options()[0];
    expect(c.querySelector(".kb-attmark--asks")).not.toBeNull();
    expect(c.querySelector(".kb-term-switcher__shape")).toBeNull();
    // No other group repeats it.
    expect(options().length).toBe(3);
  });

  it("sheet: the listbox keys still walk the list and Enter navigates after the sheet closes", async () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    const list = screen.getByRole("listbox");
    fireEvent.keyDown(list, { key: "ArrowDown" });
    fireEvent.keyDown(list, { key: "ArrowDown" });
    fireEvent.keyDown(list, { key: "Enter" });
    await waitFor(() => expect(where()).toBe("/terminals/c"));
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("sheet: clicking a row navigates and closes the sheet", async () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    fireEvent.click(options().find((o) => o.getAttribute("data-term") === "b")!);
    await waitFor(() => expect(where()).toBe("/terminals/b"));
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("sheet: Escape closes it", async () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
    expect(where()).toBe("/terminals/a");
  });

  it("sheet: it owns one history entry while open (Back closes it) and gives it up on close", async () => {
    mount("a", { sheet: true });
    fireEvent.click(btn());
    expect((window.history.state as Record<string, unknown> | null)?.kbSheet).toBeTruthy();
    act(() => window.history.back());
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("sheet: the Alt chords still navigate, also while the sheet is open", async () => {
    mount("a", { sheet: true });
    chord("ArrowDown");
    await waitFor(() => expect(where()).toBe("/terminals/b"));
    fireEvent.click(btn());
    chord("ArrowUp");
    await waitFor(() => expect(where()).toBe("/terminals/c"));
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });
});

// Without CloseWatcher (jsdom has none) the terminal's own sheet has a history entry while the list is over it.
describe("the sheet over a terminal opened from the hub, in a browser's history", () => {
  function Panel({ id }: { id: string }) {
    const navigate = useNavigate();
    const { state } = useLocation();
    const close = (): void => void navigate(-hubDepth(state));
    const pop = useSheetHistory(true, close);
    return (
      <>
        <button data-testid="panel-close" onClick={() => (pop() ? undefined : close())} />
        <TermSwitcher currentId={id} sheet />
      </>
    );
  }
  function Page() {
    const id = /^\/terminals\/(.+)$/.exec(useLocation().pathname)?.[1];
    return (
      <>
        <Where />
        {id === undefined ? null : <Panel key={id} id={id} />}
      </>
    );
  }
  const settle = (): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, 40)));
  const onSheetEntry = (): boolean => typeof (window.history.state as { kbSheet?: unknown } | null)?.kbSheet === "string";

  beforeEach(() => {
    window.history.pushState({ idx: 0, key: "hub", usr: null }, "", "/terminals");
    window.history.pushState({ idx: 1, key: "a", usr: FROM_HUB_STATE }, "", "/terminals/a");
    render(
      <BrowserRouter>
        <Page />
      </BrowserRouter>,
    );
  });
  afterEach(() => vi.restoreAllMocks());

  it("a tap outside closes the list; the terminal stays and history has its length", async () => {
    const length = window.history.length;
    fireEvent.click(btn());
    fireEvent.click(document.querySelector("[data-kb-scrim]")!);
    await settle();
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    expect(where()).toBe("/terminals/a");
    expect(onSheetEntry()).toBe(true);
    expect(window.history.length).toBe(length);
  });

  it("choosing another terminal is one navigation, and Close then lands on the hub", async () => {
    const push = vi.spyOn(window.history, "pushState");
    fireEvent.click(btn());
    fireEvent.click(rowOf("c"));
    await settle();
    expect(where()).toBe("/terminals/c");
    // The terminal's page, and its sheet's entry.
    expect(push).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByTestId("panel-close"));
    await settle();
    expect(where()).toBe("/terminals");
  });

  it("choosing the terminal on screen only closes the list", async () => {
    fireEvent.click(btn());
    fireEvent.click(rowOf("a"));
    await settle();
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    expect(where()).toBe("/terminals/a");
    expect(onSheetEntry()).toBe(true);
  });

  it("disconnecting the terminal on screen leads to the hub", async () => {
    act(() => hold(["a", "c"]));
    fireEvent.click(btn());
    const row = [...screen.getByTestId("kb-term-switcher-open").querySelectorAll("a")].find((el) => el.getAttribute("data-term") === "a")!;
    fireEvent.click(row.parentElement!.querySelector('[data-testid="kb-term-switcher-disconnect"]')!);
    await settle();
    expect(where()).toBe("/terminals");
  });
});

// Fixture: a and b in project p, c in q, all live; x (project p) has ended.
describe("the sheet's Open group", () => {
  const openLinks = (): HTMLElement[] => [...screen.getByTestId("kb-term-switcher-open").querySelectorAll<HTMLElement>("a")];
  const ids = (els: HTMLElement[]): Array<string | null> => els.map((el) => el.getAttribute("data-term"));
  const closeOf = (id: string): HTMLElement =>
    openLinks()
      .find((el) => el.getAttribute("data-term") === id)!
      .parentElement!.querySelector<HTMLElement>('[data-testid="kb-term-switcher-disconnect"]')!;
  const press = (id: string): void => {
    act(() => closeOf(id).focus());
    fireEvent.click(closeOf(id));
  };
  const openSheet = (current = "a"): void => {
    mount(current, { sheet: true });
    fireEvent.click(btn());
  };

  it("leads the sheet with links in opening order; the listbox holds the rest", () => {
    hold(["c", "a"]);
    openSheet();
    const group = screen.getAllByRole("group")[0];
    expect(group).toBe(screen.getByTestId("kb-term-switcher-open"));
    expect(screen.getByRole("group", { name: "Open" })).toBe(group);
    expect(ids(openLinks())).toEqual(["c", "a"]);
    expect(openLinks().map((el) => el.getAttribute("aria-current"))).toEqual([null, "page"]);
    expect(openLinks()[0].getAttribute("href")).toBe("/terminals/c");
    expect(ids(options())).toEqual(["b"]);
    // An option may not hold a button: the group is not inside the listbox.
    expect(screen.getByRole("listbox").contains(group)).toBe(false);
    // Both are called the same, so each control also says the project.
    const titles = openLinks().map((el) => el.querySelector(".kb-term-switcher__title")!.textContent);
    expect(titles[0]).toBe(titles[1]);
    expect(screen.getByRole("button", { name: `Disconnect ${titles[0]}, q` })).toBe(closeOf("c"));
    expect(screen.getByRole("button", { name: `Disconnect ${titles[0]}, p` })).toBe(closeOf("a"));
  });

  it("a held terminal that needs you stays in Open and is not repeated under Needs you", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "c" ? term("c", { cwd: "/work/q", blocked: true }) : t));
    hold(["c", "a"]);
    openSheet();
    expect(ids(screen.getAllByTestId("kb-term-switcher-row"))).toEqual(["c", "a", "b"]);
    expect(screen.queryByText("Needs you")).toBeNull();
    expect(openLinks()[0].getAttribute("data-mark")).toBe("asks");
  });

  it("an ended terminal is listed while it is held, and the trigger still counts the live ones", () => {
    hold(["x", "a"]);
    openSheet();
    expect(ids(openLinks())).toEqual(["x", "a"]);
    expect(openLinks()[0].getAttribute("data-run")).toBe("ended");
    expect(screen.getByTestId("kb-term-switcher-count").textContent).toBe("3");
  });

  it("is not there with one held terminal, and never in the desktop popover", async () => {
    hold(["a"]);
    const one = mount("a", { sheet: true });
    fireEvent.click(btn());
    expect(screen.queryByTestId("kb-term-switcher-open")).toBeNull();
    expect(ids(options())).toEqual(["b", "a", "c"]);
    one.unmount();
    await new Promise((r) => setTimeout(r, 10));
    hold(["a", "b"]);
    mount("a");
    fireEvent.click(btn());
    expect(screen.queryByTestId("kb-term-switcher-open")).toBeNull();
    expect(ids(options())).toEqual(["a", "b", "c"]);
  });

  it("a tap closes the sheet, then opens the terminal, prepared; the touch press alone prepares nothing", async () => {
    hold(["c", "a"]);
    openSheet();
    const down = new Event("pointerdown", { bubbles: true, cancelable: true });
    Object.defineProperty(down, "pointerType", { value: "touch" });
    fireEvent(openLinks()[0], down);
    expect(x.prepare).not.toHaveBeenCalled();
    fireEvent.click(openLinks()[0]);
    expect(x.prepare.mock.calls).toEqual([["c"]]);
    await waitFor(() => expect(where()).toBe("/terminals/c"));
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("a tap on the terminal on screen closes the sheet and adds no history entry", async () => {
    hold(["c", "a"]);
    openSheet();
    fireEvent.click(openLinks()[1]);
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
    expect(where()).toBe("/terminals/a");
    expect(screen.getByTestId("where").getAttribute("data-nav")).toBe("POP");
    expect(x.prepare).not.toHaveBeenCalled();
  });

  it("disconnecting another terminal keeps the sheet; focus goes to the row beside it, then to the list", () => {
    hold(["c", "b", "a"]);
    openSheet();
    press("c");
    expect(closedIds()).toEqual(["c"]);
    expect(ids(openLinks())).toEqual(["b", "a"]);
    expect(document.activeElement).toBe(openLinks()[0]);
    // One is left: no group any more, so the list takes the focus with that terminal active.
    press("b");
    expect(screen.queryByTestId("kb-term-switcher-open")).toBeNull();
    const list = screen.getByRole("listbox");
    expect(document.activeElement).toBe(list);
    expect(document.getElementById(list.getAttribute("aria-activedescendant")!)!.getAttribute("data-term")).toBe("a");
    expect(where()).toBe("/terminals/a");
    expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
  });

  it("disconnecting the terminal on screen closes the sheet and opens the one looked at last", async () => {
    hold(["c", "a", "b"]);
    setLastShown("c");
    openSheet();
    press("a");
    await waitFor(() => expect(where()).toBe("/terminals/c"));
    expect(closedIds()).toEqual(["a"]);
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("Tab in the list does not close the sheet while the group is above it, so its controls can be reached", () => {
    hold(["c", "a"]);
    openSheet();
    const list = screen.getByRole("listbox");
    expect(list.tabIndex).toBe(0);
    fireEvent.keyDown(list, { key: "Tab", shiftKey: true });
    expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
  });
});
