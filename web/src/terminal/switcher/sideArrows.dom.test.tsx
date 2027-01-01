// @vitest-environment jsdom
//
// SIDEARROWS: Alt+Right and Alt+Left over a page whose terminals are inputs. The whole page of a terminal (its cards,
// two panes, the browser's Back) is in `routes/termPage.split.dom.test.tsx`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation, useParams } from "react-router-dom";

const m = vi.hoisted(() => ({ terms: [] as unknown[], isLoading: false }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: m.terms, isLoading: m.isLoading, isError: false }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../enginePool", async () => ({ ...(await import("../hub/openTestKit")), prepareTerminal: () => {} }));
vi.mock("../useOpenTerminals", () => import("../hub/openTestKit"));
vi.mock("../pause/usePause", () => ({ usePauseActions: () => ({ pause: vi.fn() }) }));
vi.mock("../peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }),
}));

import { __resetToasts, peekToasts } from "../../lib/toast";
import { dropFocusIntent } from "../focusIntent";
import { LiveTerminal } from "../focusTestKit";
import { resetOpen } from "../hub/openTestKit";
import { mkTerm } from "../hub/switchTestKit";
import { resetSideArrowsForTest, setSideArrows, sideArrowOf } from "./sideArrows";
import { NOWHERE } from "./sideArrowsPage";
import TermSwitcher from "./TermSwitcher";
import { noteVisit, resetVisitsForTest } from "./visits";

function TermPage() {
  const { id = "" } = useParams();
  noteVisit(id);
  return (
    <div className="kb-termshell" key={id}>
      <TermSwitcher currentId={id} />
      <LiveTerminal id={id} />
      <div className="kb-convview" tabIndex={-1} data-testid="reader" />
      <textarea data-testid="composer" />
      <button data-testid="in-rail">Files</button>
      <div role="dialog" aria-label="other">
        <input data-testid="in-dialog" />
      </div>
    </div>
  );
}
function Where() {
  return <i data-testid="where">{useLocation().pathname}</i>;
}
function open(id: string): void {
  render(
    <MemoryRouter initialEntries={[`/terminals/${id}`]}>
      <Routes>
        <Route path="/terminals" element={<TermSwitcher currentId={null} keyOnly />} />
        <Route path="/terminals/:id" element={<TermPage />} />
      </Routes>
      <Where />
    </MemoryRouter>,
  );
}
const at = (): string => screen.getByTestId("where").textContent!.replace("/terminals/", "");
const input = (id: string): HTMLElement => screen.getByTestId(`input-${id}`);
const focus = (el: HTMLElement): void => act(() => el.focus());
/** False: the page took the key. */
const press = (key: "ArrowLeft" | "ArrowRight", over: KeyboardEventInit = {}): boolean =>
  fireEvent.keyDown(document.activeElement ?? document.body, { key, code: key, altKey: true, ...over });
const said = (): string[] => peekToasts().map((t) => t.msg);

beforeEach(() => {
  window.localStorage.clear();
  resetSideArrowsForTest();
  resetVisitsForTest();
  __resetToasts();
  m.isLoading = false;
  // One project, so the list is a, b, c, d; b and d need the operator.
  m.terms = ["a", "b", "c", "d"].map((id, i) => mkTerm(id, { cwd: "/w/p", started_unix: 10 + i, blocked: id === "b" || id === "d" }));
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }));
});
afterEach(() => {
  cleanup();
  dropFocusIntent();
  resetOpen();
  vi.unstubAllGlobals();
});

describe("sideArrowOf", () => {
  const ev = (code: string, o = {}) => ({ altKey: true, ctrlKey: false, metaKey: false, shiftKey: false, code, ...o });
  it("is Alt alone with the two arrows, and nothing with Shift or while the switch is off", () => {
    expect([sideArrowOf(ev("ArrowRight")), sideArrowOf(ev("ArrowLeft"))]).toEqual(["needs", "back"]);
    expect(sideArrowOf(ev("ArrowUp"))).toBeNull();
    for (const o of [{ altKey: false }, { shiftKey: true }, { ctrlKey: true }, { metaKey: true }, { isComposing: true }]) {
      expect(sideArrowOf(ev("ArrowLeft", o)), JSON.stringify(o)).toBeNull();
    }
    setSideArrows(false);
    expect([sideArrowOf(ev("ArrowRight")), sideArrowOf(ev("ArrowLeft"))]).toEqual([null, null]);
  });
});

describe("Alt+Right", () => {
  it("goes to the one that needs him and pressed again to the next, the keyboard along", () => {
    open("a");
    focus(input("a"));
    for (const to of ["b", "d", "b"]) {
      expect(press("ArrowRight")).toBe(false);
      expect(at()).toBe(to);
      expect(document.activeElement).toBe(input(to));
    }
    expect(said()).toEqual([]);
  });

  it("with none he stays with the keyboard where it is, one line says so, and the program never gets the key", () => {
    m.terms = [mkTerm("a", { blocked: true }), mkTerm("c")];
    open("a");
    focus(input("a"));
    const got: string[] = [];
    input("a").addEventListener("keydown", (e) => got.push(e.key));
    expect([press("ArrowRight"), press("ArrowRight")]).toEqual([false, false]);
    expect([at(), document.activeElement]).toEqual(["a", input("a")]);
    expect(said()).toEqual([NOWHERE.needs]);
    expect(got).toEqual([]);
  });

  it("says nothing about who needs him before the list is there", () => {
    m.terms = [];
    m.isLoading = true;
    open("a");
    press("ArrowRight");
    expect(said()).toEqual([NOWHERE.unread]);
  });
});

describe("Alt+Left", () => {
  it("goes back to where he was working after Alt+Right, and then back and forth", () => {
    open("c");
    focus(input("c"));
    press("ArrowRight");
    expect(at()).toBe("d");
    for (const to of ["c", "d", "c"]) {
      expect(press("ArrowLeft")).toBe(false);
      expect(at()).toBe(to);
      expect(document.activeElement).toBe(input(to));
    }
  });

  it.each([
    ["none", null],
    ["one that is gone", "z"],
  ])("with %s he stays and one line says so", (_what, before) => {
    if (before !== null) noteVisit(before);
    open("a");
    focus(input("a"));
    expect(press("ArrowLeft")).toBe(false);
    expect([at(), document.activeElement]).toEqual(["a", input("a")]);
    expect(said()).toEqual([NOWHERE.back]);
  });
});

describe("where and how", () => {
  it.each(["reader", "composer", "in-rail"])("from the %s, with the keyboard into the terminal that opens", (from) => {
    open("a");
    focus(screen.getByTestId(from));
    press("ArrowRight");
    expect(at()).toBe("b");
    expect(document.activeElement).toBe(input("b"));
  });

  it("not from a dialog", () => {
    noteVisit("c");
    open("a");
    focus(screen.getByTestId("in-dialog"));
    press("ArrowRight");
    press("ArrowLeft");
    expect([at(), said()]).toEqual(["a", []]);
  });

  it("a held key goes one terminal on, and no repeat reaches the terminal that opens", () => {
    open("a");
    focus(input("a"));
    const got: string[] = [];
    const note = (e: Event): void => void got.push((e as KeyboardEvent).key);
    document.addEventListener("keydown", note);
    press("ArrowRight");
    press("ArrowRight", { repeat: true });
    // Alt is let go of first: what repeats is the bare arrow.
    press("ArrowRight", { repeat: true, altKey: false });
    document.removeEventListener("keydown", note);
    expect([at(), document.activeElement]).toEqual(["b", input("b")]);
    expect(got).toEqual([]);
  });

  it("off, and with Shift, the program gets both keys and the button names neither", () => {
    noteVisit("c");
    open("a");
    const btn = screen.getByTestId("kb-term-switcher-btn");
    expect(btn.title).toContain("Alt+Left");
    focus(input("a"));
    const got: string[] = [];
    input("a").addEventListener("keydown", (e) => got.push(e.key));
    expect([press("ArrowLeft", { shiftKey: true }), press("ArrowRight", { shiftKey: true })]).toEqual([true, true]);
    act(() => setSideArrows(false));
    expect([press("ArrowLeft"), press("ArrowRight")]).toEqual([true, true]);
    expect(got).toEqual(["ArrowLeft", "ArrowRight", "ArrowLeft", "ArrowRight"]);
    expect([at(), said()]).toEqual(["a", []]);
    expect(btn.title).not.toContain("Alt+Left");
  });

  it("on the Terminals page both are the browser's Back and Forward", () => {
    noteVisit("c");
    render(
      <MemoryRouter initialEntries={["/terminals"]}>
        <TermSwitcher currentId={null} keyOnly />
      </MemoryRouter>,
    );
    expect([press("ArrowLeft"), press("ArrowRight")]).toEqual([true, true]);
  });
});
