// @vitest-environment jsdom
//
// KEYJUMP: the key that opens the list of terminals, over a page whose terminals are inputs: where it works, what is
// chosen, what a text finds, the digits, the actions, and where the keyboard goes.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation, useParams } from "react-router-dom";
import type { TermRow } from "../../api/terms";

const m = vi.hoisted(() => ({ terms: [] as unknown[], live: [] as unknown[], pause: vi.fn() }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: false, isError: false }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: m.live, loading: false }) }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../enginePool", async () => ({ ...(await import("../hub/openTestKit")), prepareTerminal: () => {} }));
vi.mock("../useOpenTerminals", () => import("../hub/openTestKit"));
vi.mock("../pause/usePause", () => ({ usePauseActions: () => ({ pause: m.pause }) }));
vi.mock("../peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }),
}));

import { resetPaletteChordForTest, setPaletteChord } from "../commands/palette/paletteChord";
import { askFocus, dropFocusIntent } from "../focusIntent";
import { LiveTerminal } from "../focusTestKit";
import { resetPlacesForTest } from "../groups/heldPlaces";
import { hold, resetOpen, setLastShown } from "../hub/openTestKit";
import { keepScope, resetScopeForTest } from "../hub/scopeHere";
import { isFromHub } from "../hub/termHub";
import { mkLive } from "../hub/switchTestKit";
import { __resetMarks, setMarks } from "../notify/attention";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { PaneContext, paneRole } from "../split/paneContext";
import { BarConversationContext } from "./barConversation";
import { publishColumnSize } from "../hub/columnSize";
import { resetJumpChordForTest, setJumpChord } from "./jumpChord";
import TermSwitcher from "./TermSwitcher";
import { noteVisit, resetVisitsForTest } from "./visits";

function term(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "claude",
    cwd: "/work/p",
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
    session_id: `s-${id}`,
    state: null,
    blocked: false,
    ...o,
  };
}

let coarse = false;
let rail: TermRailContextValue = { termId: "", harness: "" };
let conversation: { onClick: () => void; pressed?: boolean; disabled?: boolean } | null = null;
let phone = false;
let ready = true;

function Where() {
  const at = useLocation();
  return <div data-testid="where" data-hub={String(isFromHub(at.state))}>{at.pathname + at.search}</div>;
}
function TermPage() {
  const { id = "" } = useParams();
  noteVisit(id);
  return (
    <TermRailContext.Provider value={rail}>
      <div className="kb-termshell" key={id}>
        <div data-testid="kb-terminal" data-kb-pane={id}>
          <BarConversationContext.Provider value={conversation}>
            <TermSwitcher currentId={id} iconOnly sheet={phone} />
          </BarConversationContext.Provider>
          <LiveTerminal id={id} ready={ready} />
          <textarea data-testid="composer" />
        </div>
        <aside id="rail">
          <button data-testid="in-rail">Files</button>
        </aside>
        <div role="dialog" aria-label="other">
          <input data-testid="in-dialog" />
        </div>
      </div>
    </TermRailContext.Provider>
  );
}
/** As the app: what the address says is kept before anything makes a link. */
function Keep() {
  const at = useLocation();
  keepScope(at.pathname, at.search);
  return null;
}
function tree(path: string) {
  return (
    <MemoryRouter initialEntries={[path]}>
      <Keep />
      <Routes>
        <Route path="/terminals" element={<TermSwitcher currentId={null} keyOnly />} />
        <Route path="/terminals/:id" element={<TermPage />} />
      </Routes>
      <Where />
    </MemoryRouter>
  );
}
const open = (path = "/terminals/a") => render(tree(path));

const input = (id: string): HTMLElement => screen.getByTestId(`input-${id}`);
const field = (): HTMLInputElement => screen.getByRole("combobox");
const list = (): HTMLElement | null => screen.queryByTestId("kb-term-switcher-pop");
const rows = (): HTMLElement[] => screen.queryAllByTestId("kb-term-switcher-row");
const ids = (): string[] => rows().map((r) => r.dataset.term!);
const numbers = (): (string | undefined)[] => rows().map((r) => r.querySelector('[data-testid="kb-term-switcher-num"]')?.textContent ?? undefined);
const actions = (): string[] => screen.queryAllByTestId("kb-term-switcher-act").map((a) => a.dataset.act!);
const action = (id: string): HTMLElement => screen.getAllByTestId("kb-term-switcher-act").find((a) => a.dataset.act === id)!;
/** The option that Enter would open: a terminal's id, or an action's. */
const chosen = (): string | undefined => {
  const el = document.getElementById(field().getAttribute("aria-activedescendant")!)!;
  expect(el.getAttribute("aria-selected")).toBe("true");
  return el.dataset.term ?? el.dataset.act;
};
const where = (): string => screen.getByTestId("where").textContent!;
/** The key, pressed where the keyboard is. False: the page took it. */
const jump = (over: KeyboardEventInit = {}): boolean =>
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "j", code: "KeyJ", altKey: true, ...over });
const key = (k: string, over: KeyboardEventInit = {}): boolean => fireEvent.keyDown(document.activeElement!, { key: k, ...over });
const type = (text: string): void => void fireEvent.change(field(), { target: { value: text } });
const focus = (el: HTMLElement): void => act(() => el.focus());

beforeEach(() => {
  coarse = false;
  phone = false;
  ready = true;
  rail = { termId: "a", harness: "claude" };
  conversation = null;
  m.live = [];
  m.pause.mockReset();
  m.terms = [term("a", { started_unix: 10 }), term("b", { started_unix: 20 }), term("c", { started_unix: 30, cwd: "/work/q" })];
  window.localStorage.clear();
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: coarse && q.includes("coarse"), addEventListener() {}, removeEventListener() {} }));
  resetPaletteChordForTest();
  resetJumpChordForTest();
  resetVisitsForTest();
  resetScopeForTest();
  resetPlacesForTest();
});
afterEach(async () => {
  cleanup();
  dropFocusIntent();
  resetOpen();
  __resetMarks();
  vi.unstubAllGlobals();
  await new Promise((r) => setTimeout(r, 10));
});

describe("the key opens the list", () => {
  it.each([
    ["the terminal", () => input("a")],
    ["the composer", () => screen.getByTestId("composer")],
    ["the side panel", () => screen.getByTestId("in-rail")],
  ])("from %s; the program never gets it, and the key or Escape gives the keyboard back to it", (_what, from) => {
    open();
    const got: string[] = [];
    from().addEventListener("keydown", (e) => got.push(e.key));
    for (const leave of [() => jump(), () => key("Escape"), () => key("Tab")]) {
      focus(from());
      expect(jump()).toBe(false);
      expect(document.activeElement).toBe(field());
      leave();
      expect(list()).toBeNull();
      expect(document.activeElement).toBe(from());
    }
    expect(got).toEqual([]);
    expect(where()).toBe("/terminals/a");
  });

  it("with nothing focused, and leaves it so", () => {
    open();
    jump();
    expect(document.activeElement).toBe(field());
    key("Escape");
    expect(document.activeElement).toBe(document.body);
  });

  it.each(["Escape", "Tab"])("%s held down closes the list, and none of it reaches the program; the next key does", (k) => {
    open();
    const got: string[] = [];
    input("a").addEventListener("keydown", (e) => got.push(e.key));
    focus(input("a"));
    jump();
    key(k);
    expect(document.activeElement).toBe(input("a"));
    expect(key(k, { repeat: true })).toBe(false);
    key("x");
    expect(got).toEqual(["x"]);
  });

  it("over a terminal that is still to get the keyboard: Escape gives it to that", () => {
    ready = false;
    const view = open();
    act(() => askFocus("a"));
    jump();
    ready = true;
    view.rerender(tree("/terminals/a"));
    expect(document.activeElement).toBe(field());
    key("Escape");
    expect(document.activeElement).toBe(input("a"));
  });

  it("held down it opens once", () => {
    open();
    jump();
    expect(jump({ repeat: true })).toBe(false);
    expect(list()).not.toBeNull();
  });

  it("not in a dialog, not with another key beside Alt, not while a text is composed", () => {
    open();
    focus(screen.getByTestId("in-dialog"));
    expect(jump()).toBe(true);
    focus(input("a"));
    for (const over of [{ ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { altKey: false }, { isComposing: true }]) expect(jump(over)).toBe(true);
    expect(list()).toBeNull();
  });

  it("is the physical key: Option on a Mac writes another letter", () => {
    open();
    jump({ key: "∆" });
    expect(list()).not.toBeNull();
  });

  it("is the active pane's", () => {
    render(
      <MemoryRouter>
        <PaneContext.Provider value={paneRole(false, false)}>
          <TermSwitcher currentId="a" />
        </PaneContext.Provider>
      </MemoryRouter>,
    );
    expect(jump()).toBe(true);
    expect(list()).toBeNull();
  });

  it("is the one that is set, and the button names it; Off binds nothing", () => {
    open();
    const btn = screen.getByTestId("kb-term-switcher-btn");
    expect(btn.title).toContain("Alt+J opens the list");
    expect(btn.getAttribute("aria-keyshortcuts")!.split(" ")[0]).toBe("Alt+J");
    act(() => void setJumpChord("alt+p"));
    expect(btn.title).toContain("Alt+P opens the list");
    expect(jump()).toBe(true);
    jump({ code: "KeyP" });
    expect(list()).not.toBeNull();
    jump({ code: "KeyP" });
    act(() => void setJumpChord("off"));
    expect(btn.title).not.toContain("opens the list");
    expect(jump({ code: "KeyP" })).toBe(true);
  });

  it("leaves Alt+J to commands that had it", () => {
    act(() => setPaletteChord("alt+j"));
    open();
    expect(jump()).toBe(true);
    expect(list()).toBeNull();
    jump({ code: "Semicolon" });
    expect(list()).not.toBeNull();
  });
});

describe("the terminal that was open before", () => {
  it("is chosen, so the key and Enter go back and forth between two, with the keyboard", () => {
    noteVisit("c");
    open();
    focus(input("a"));
    for (const [to, from] of [["c", "a"], ["a", "c"], ["c", "a"]]) {
      jump();
      expect(chosen()).toBe(to);
      expect(rows().find((r) => r.dataset.term === to)!.textContent).toContain("last visited");
      key("Enter");
      expect(where()).toBe(`/terminals/${to}`);
      expect(screen.queryByTestId(`input-${from}`)).toBeNull();
      expect(document.activeElement).toBe(input(to));
    }
  });

  it("without one the first other terminal is chosen, and no row is called the last", () => {
    open();
    jump();
    expect(chosen()).toBe("b");
    expect(list()!.textContent).not.toContain("last visited");
  });

  it("one that has ended is not: the one that needs him is chosen instead", () => {
    noteVisit("gone");
    m.terms = [...m.terms, term("gone", { pane_dead: true }), term("z", { blocked: true, cwd: "/work/q" })];
    open();
    jump();
    expect(chosen()).toBe("z");
    expect(list()!.textContent).not.toContain("last visited");
  });
});

describe("a text finds", () => {
  beforeEach(() => {
    m.live = [mkLive("s-b", { name: "Perché la città", name_source: "derived" }), mkLive("s-c", { name: "Ship it", name_source: "derived" })];
  });

  it("terminals by name, without accents and capitals, and by project; the first one is chosen, Enter opens it", () => {
    open();
    jump();
    type("PERCHE citta");
    expect(ids()).toEqual(["b"]);
    expect(chosen()).toBe("b");
    type("q");
    expect(ids()).toEqual(["c"]);
    key("Enter");
    expect(where()).toBe("/terminals/c");
    expect(document.activeElement).toBe(input("c"));
  });

  it("actions too", () => {
    open();
    jump();
    type("all keys");
    expect(ids()).toEqual([]);
    expect(chosen()).toBe("keys");
  });

  it("nothing: one plain line, and Enter does nothing; the empty field has everything again", () => {
    open();
    jump();
    type("zzz");
    expect(screen.getByTestId("kb-term-switcher-says").textContent).toBe("Nothing found.");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(field().getAttribute("aria-expanded")).toBe("false");
    key("Enter");
    expect(where()).toBe("/terminals/a");
    type("");
    expect(screen.getByTestId("kb-term-switcher-says").textContent).toBe("");
    expect(ids()).toHaveLength(3);
    expect(chosen()).toBe("b");
  });

  it("Space is a letter in the field; the arrows, Home and End walk; Shift+Enter opens beside", () => {
    open();
    jump();
    expect(key(" ")).toBe(true);
    expect(where()).toBe("/terminals/a");
    key("End");
    expect(chosen()).toBe("keys");
    key("ArrowDown");
    expect(chosen()).toBe(ids()[0]);
    key("ArrowUp");
    expect(chosen()).toBe("keys");
    key("Home");
    expect(chosen()).toBe(ids()[0]);
    type("ship");
    key("Enter", { shiftKey: true });
    expect(where()).toBe("/terminals/a?beside=c");
  });

  it("keys of a text that is being composed are left alone", () => {
    open();
    jump();
    const e = createEvent.keyDown(field(), { key: "Enter", isComposing: true });
    fireEvent(field(), e);
    expect(e.defaultPrevented).toBe(false);
    expect(where()).toBe("/terminals/a");
  });
});

describe("the digits", () => {
  it("the first nine rows show one, and it opens that row", () => {
    m.terms = Array.from({ length: 11 }, (_, i) => term(i === 0 ? "a" : `t${i}`, { started_unix: i }));
    open();
    jump();
    expect(numbers()).toEqual(["1", "2", "3", "4", "5", "6", "7", "8", "9", undefined, undefined]);
    expect(rows()[2].getAttribute("aria-keyshortcuts")).toBe("3");
    const to = ids()[2];
    expect(key("3")).toBe(false);
    expect(where()).toBe(`/terminals/${to}`);
    expect(document.activeElement).toBe(input(to));
  });

  it("with text in the field they are text, and no number shows; so is one that no row has", () => {
    open();
    jump();
    expect(key("7")).toBe(true);
    type("b");
    expect(numbers().every((n) => n === undefined)).toBe(true);
    expect(key("1")).toBe(true);
    expect(where()).toBe("/terminals/a");
  });

  it("do not move while the list is open: not when a state changes, not when a terminal ends or starts", () => {
    const view = open();
    jump();
    const order = ids();
    expect(order).toEqual(["a", "b", "c"]);
    m.terms = m.terms.map((t) => ((t as TermRow).id === "a" ? term("a", { started_unix: 10, blocked: true }) : t));
    act(() => setMarks({ c: { asks: true, finishedUnseen: false } }));
    expect(ids()).toEqual(order);
    expect(numbers()).toEqual(["1", "2", "3"]);
    m.terms = [...m.terms.filter((t) => (t as TermRow).id !== "b"), term("n", { started_unix: 99 })];
    act(() => setMarks({}));
    expect(ids()).toEqual([...order, "n"]);
    expect(numbers()).toEqual(["1", "2", "3", undefined]);
    expect(rows()[1].getAttribute("aria-disabled")).toBe("true");
    expect(rows()[1].textContent).toContain("ended");
    // The number of the one that ended opens nothing, and writes nothing.
    expect(key("2")).toBe(false);
    // It was the chosen one: Enter goes to no other in its place, nor does a click.
    expect(chosen()).toBe("b");
    key("Enter");
    fireEvent.click(rows()[1]);
    expect(where()).toBe("/terminals/a");
    expect(list()).not.toBeNull();
    key("3");
    expect(where()).toBe("/terminals/c");
    view.unmount();
  });
});

describe("Alt with the arrows", () => {
  // Every terminal it opens is held from then on and is the one on screen: neither may move a row, or two of three
  // hand the keyboard to each other and the third is never reached.
  it.each([
    ["ArrowDown", ["b", "c", "a", "b"]],
    ["ArrowUp", ["c", "b", "a", "c"]],
  ])("%s goes through three terminals of three projects, also while one needs him", (k, way) => {
    for (const blocked of [null, "a", "b", "c"]) {
      m.terms = ["a", "b", "c"].map((id, i) => term(id, { cwd: `/work/p${i}`, started_unix: 30 - i, blocked: id === blocked }));
      const held = ["a"];
      hold(held);
      open();
      for (const id of way) {
        fireEvent.keyDown(document.body, { key: k, code: k, altKey: true });
        expect(where(), `${blocked} needs him`).toBe(`/terminals/${id}`);
        if (!held.includes(id)) held.push(id);
        act(() => hold(held));
      }
      cleanup();
      resetOpen();
    }
  });
});

describe("the actions", () => {
  it("only what can be done now, and never more than six", () => {
    open();
    jump();
    expect(actions()).toEqual(["new", "pause", "keys"]);
    cleanup();
    rail = { ...rail, railToggle: { open: true, toggle: () => {}, controlsId: "rail" } };
    conversation = { onClick: () => {}, pressed: false, disabled: true };
    open();
    jump();
    expect(actions()).toEqual(["new", "panel", "pause", "keys"]);
    cleanup();
    conversation = { onClick: () => {}, pressed: true };
    open();
    jump();
    expect(actions()).toEqual(["new", "view", "panel", "pause", "keys"]);
    // Where the left column is on the page its next size is one more: that is all six.
    const go = vi.fn();
    act(() => publishColumnSize({ next: "medium", go }));
    expect(actions()).toEqual(["new", "view", "panel", "size", "pause", "keys"]);
    expect(action("size").textContent).toContain("Make the left column medium");
    expect(action("size").getAttribute("aria-keyshortcuts")).toBe("Alt+Shift+J");
    fireEvent.click(action("size"));
    expect(go).toHaveBeenCalledTimes(1);
    act(() => publishColumnSize(null));
    jump();
    expect(action("view").textContent).toBe("Show terminal");
    expect(action("panel").textContent).toBe("Hide right panel");
    expect(action("keys").querySelector("kbd")!.textContent).toBe("?");
    expect(action("keys").getAttribute("aria-keyshortcuts")).toBe("?");
  });

  it("no panel under a conversation that fills the window", () => {
    rail = { ...rail, railToggle: { open: true, toggle: () => {}, controlsId: "rail" } };
    open();
    const reader = document.createElement("div");
    reader.dataset.kbReader = "full";
    document.body.append(reader);
    jump();
    reader.remove();
    expect(actions()).toEqual(["new", "pause", "keys"]);
  });

  it("Enter held on an action is not typed into the terminal", () => {
    open();
    const got: string[] = [];
    input("a").addEventListener("keydown", (e) => got.push(e.key));
    focus(input("a"));
    jump();
    key("End");
    key("Enter");
    expect(document.activeElement).toBe(input("a"));
    key("Enter", { repeat: true });
    expect(got).toEqual([]);
  });

  it("New session goes to the launcher, for this terminal's project", () => {
    open();
    jump();
    fireEvent.click(action("new"));
    expect(where()).toBe("/terminals?launch=1&from=a");
  });

  it("each runs with the keyboard back where it was", () => {
    const at: [string, Element | null][] = [];
    const log = (what: string) => () => void at.push([what, document.activeElement]);
    rail = { ...rail, railToggle: { open: false, toggle: log("panel"), controlsId: "rail" } };
    conversation = { onClick: log("view"), pressed: false };
    m.pause.mockImplementation(log("pause"));
    window.addEventListener("kb:keyhelp.toggle", log("keys"), { once: true });
    open();
    focus(input("a"));
    for (const id of ["view", "panel", "pause", "keys"]) {
      jump();
      while (chosen() !== id) key("ArrowDown");
      key("Enter");
      expect(list()).toBeNull();
    }
    expect(at).toEqual(["view", "panel", "pause", "keys"].map((id) => [id, input("a")]));
    expect(m.pause.mock.calls[0][0]).toMatchObject({ id: "a" });
  });

  it("a panel that is hidden with the keyboard in it gives the keyboard to the terminal", () => {
    rail = { ...rail, railToggle: { open: true, toggle: () => {}, controlsId: "rail" } };
    open();
    focus(screen.getByTestId("in-rail"));
    jump();
    fireEvent.click(action("panel"));
    expect(document.activeElement).toBe(input("a"));
  });
});

describe("where there is no title bar", () => {
  it("the Terminals page: the last terminal is chosen, and Back is the way to the page", () => {
    noteVisit("c");
    open("/terminals");
    expect(screen.queryByTestId("kb-term-switcher-btn")).toBeNull();
    jump();
    expect(chosen()).toBe("c");
    expect(actions()).toEqual(["new", "keys"]);
    key("Enter");
    expect(where()).toBe("/terminals/c");
    expect(screen.getByTestId("where").dataset.hub).toBe("true");
    expect(document.activeElement).toBe(input("c"));
  });

  it("there, beside is beside the terminal seen last", () => {
    setLastShown("b");
    open("/terminals");
    jump();
    type("q");
    key("Enter", { shiftKey: true });
    expect(where()).toBe("/terminals/b?beside=c");
  });

  it("the key of the list is the only one there", () => {
    open("/terminals");
    expect(fireEvent.keyDown(document.body, { key: "ArrowDown", code: "ArrowDown", altKey: true })).toBe(true);
    expect(where()).toBe("/terminals");
  });
});

describe("a touch device", () => {
  it("a tap on the button does not bring the soft keyboard up; the key of a hardware keyboard goes to the field", () => {
    coarse = true;
    open();
    fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    expect(document.activeElement).toBe(screen.getByRole("listbox"));
    fireEvent.click(screen.getByTestId("kb-term-switcher-btn"));
    focus(input("a"));
    jump();
    expect(document.activeElement).toBe(field());
  });

  it("the phone's sheet looks as it did; the key opens it on the last terminal and closes it", async () => {
    phone = true;
    noteVisit("c");
    open();
    focus(screen.getByTestId("composer"));
    jump();
    const sheet = document.getElementById("kb-term-switcher-sheet")!;
    expect(sheet).not.toBeNull();
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(numbers().every((n) => n === undefined)).toBe(true);
    expect(actions()).toEqual([]);
    const active = document.getElementById(screen.getByRole("listbox").getAttribute("aria-activedescendant")!)!;
    expect(active.dataset.term).toBe("c");
    jump();
    await waitFor(() => expect(document.getElementById("kb-term-switcher-sheet")).toBeNull());
    expect(where()).toBe("/terminals/a");
  });

  it("there, a last terminal that is under Open has the focus", () => {
    phone = true;
    noteVisit("c");
    hold(["c", "a"]);
    open();
    jump();
    expect((document.activeElement as HTMLElement).dataset.term).toBe("c");
    expect(document.activeElement!.tagName).toBe("A");
  });
});

describe("in a window of one project", () => {
  const needs = (over: KeyboardEventInit = {}): boolean =>
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "n", code: "KeyN", altKey: true, ...over });
  const says = () => screen.getByTestId("kb-term-switcher-says").textContent;

  it("lists its own terminals; a text finds the others too, last and without a number", () => {
    m.terms = [term("a", { started_unix: 10 }), term("b", { started_unix: 20 }), term("c", { started_unix: 30, cwd: "/work/q" })];
    open("/terminals/a?project=p");
    jump();
    expect(ids()).toEqual(["a", "b"]);
    expect(numbers()).toEqual(["1", "2"]);
    type("claude");
    expect(ids()).toEqual(["a", "b", "c"]);
    expect(screen.getAllByRole("group").map((g) => g.firstElementChild!.textContent)).toContain("Elsewhere");
    type("q");
    expect(ids()).toEqual(["c"]);
    expect(numbers()).toEqual([undefined]);
    // It opens here, and the window stays the one of its project.
    key("Enter");
    expect(where()).toBe("/terminals/c?project=p");
  });

  it("the steps go round inside, and from a terminal of elsewhere to the first one inside", () => {
    open("/terminals/a?project=p");
    const down = () => fireEvent.keyDown(document.body, { key: "ArrowDown", code: "ArrowDown", altKey: true });
    down();
    expect(where()).toBe("/terminals/b?project=p");
    down();
    expect(where()).toBe("/terminals/a?project=p");
    cleanup();
    open("/terminals/c?project=p");
    down();
    expect(where()).toBe("/terminals/a?project=p");
  });

  it("Alt+N goes to the one inside that needs him, however long somebody elsewhere waits", () => {
    m.terms = [term("a"), term("b", { blocked: true }), term("c", { cwd: "/work/q", blocked: true, started_unix: 1 })];
    open("/terminals/a?project=p");
    expect(needs()).toBe(false);
    expect(where()).toBe("/terminals/b?project=p");
  });

  it("none inside: the list opens at those elsewhere and nothing else changes; Enter opens one here", () => {
    m.terms = [term("a"), term("b"), term("c", { cwd: "/work/q", blocked: true }), term("d", { cwd: "/work/r" })];
    open("/terminals/a?project=p");
    focus(input("a"));
    expect(needs()).toBe(false);
    expect(where()).toBe("/terminals/a?project=p");
    expect(ids()).toEqual(["c"]);
    expect(actions()).toEqual([]);
    expect(chosen()).toBe("c");
    expect(numbers()).toEqual([undefined]);
    // A text finds the others from here too.
    type("claude");
    expect(ids()).toEqual(["c", "d", "a", "b"]);
    type("");
    key("Escape");
    expect(document.activeElement).toBe(input("a"));
    needs();
    key("Enter");
    expect(where()).toBe("/terminals/c?project=p");
    // The next opening of the list is the ordinary one.
    jump();
    expect(ids()).toEqual(["a", "b"]);
  });

  it("Alt+Right with none inside opens that list too, and Alt+Left goes back to one of another project", () => {
    const side = (to: "ArrowRight" | "ArrowLeft") => fireEvent.keyDown(document.activeElement ?? document.body, { key: to, code: to, altKey: true });
    m.terms = [term("a"), term("b"), term("c", { cwd: "/work/q", blocked: true })];
    noteVisit("c");
    open("/terminals/a?project=p");
    expect(side("ArrowRight")).toBe(false);
    expect([where(), ids()]).toEqual(["/terminals/a?project=p", ["c"]]);
    key("Escape");
    expect(side("ArrowLeft")).toBe(false);
    expect(where()).toBe("/terminals/c?project=p");
  });

  it("those that finished unseen are under the ones that ask, and alone they open nothing", () => {
    m.terms = [term("a"), term("d", { cwd: "/work/q" }), term("e", { cwd: "/work/q", blocked: true })];
    setMarks({ d: { asks: false, finishedUnseen: true } } as never);
    open("/terminals/a?project=p");
    needs();
    expect(ids()).toEqual(["e", "d"]);
    cleanup();
    m.terms = [term("a"), term("d", { cwd: "/work/q" })];
    open("/terminals/a?project=p");
    expect(needs()).toBe(true);
    expect(list()).toBeNull();
  });

  it("nobody anywhere, or only the one on screen: the program gets the key", () => {
    m.terms = [term("a"), term("c", { cwd: "/work/q" })];
    open("/terminals/a?project=p");
    expect(needs()).toBe(true);
    cleanup();
    m.terms = [term("a"), term("c", { cwd: "/work/q", blocked: true })];
    open("/terminals/c?project=p");
    expect(needs()).toBe(true);
    expect(list()).toBeNull();
  });

  it("one that is moved out of the group while the list is open has not ended, and one that joins comes last", () => {
    const g = { group: "g_0123456789ab", group_name: "Fonts" };
    resetPlacesForTest();
    m.terms = [term("a", g), term("b", g), term("c")];
    const view = open("/terminals/a?group=g_0123456789ab");
    jump();
    expect(ids()).toEqual(["a", "b"]);
    m.terms = [term("a", g), term("b"), term("c", g)];
    act(() => resetPlacesForTest());
    view.rerender(tree("/terminals/a?group=g_0123456789ab"));
    expect(ids()).toEqual(["a", "b", "c"]);
    const b = rows().find((r) => r.dataset.term === "b")!;
    expect(b.dataset.run).not.toBe("ended");
    expect(b.getAttribute("aria-disabled")).toBeNull();
  });

  it("without a terminal of its own it says so, and a text still finds the others", () => {
    open("/terminals/a?project=nothing");
    jump();
    expect(says()).toBe("No terminals in this window.");
    type("claude");
    expect(ids()).toEqual(["a", "b", "c"]);
    expect(says()).toBe("");
  });

  it("the phone's sheet has every terminal, in this window as in one of everything", () => {
    phone = true;
    m.terms = [term("a"), term("b"), term("c", { cwd: "/work/q", blocked: true })];
    open("/terminals/a");
    jump();
    const everything = ids();
    cleanup();
    open("/terminals/a?project=p");
    jump();
    expect(ids()).toEqual(everything);
    expect(everything).toContain("c");
    // And its button counts them all: a phone has no line that says who waits elsewhere.
    expect(screen.getByTestId("kb-term-switcher-count").textContent).toBe("3");
    expect(screen.getByTestId("kb-term-switcher-needs").textContent).toBe("1");
    expect(screen.getByTestId("kb-term-switcher-btn").getAttribute("aria-label")).toBe("Terminals: 3 live, 1 needs you");
  });
});
