// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import { __resetMarks, setMarks } from "../notify/attention";

const m = vi.hoisted(() => ({
  admitted: true as boolean | null,
  terms: [] as unknown[],
  isLoading: false,
  isError: false,
}));
vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => (m.admitted === null ? null : { terminal_admitted: m.admitted }),
}));
vi.mock("../useTerms", () => ({
  useTerms: () => ({ terms: m.terms, isLoading: m.isLoading, isError: m.isError }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows: [], loading: false }),
}));

import TermSwitcher from "./TermSwitcher";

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
  return <div data-testid="where">{useLocation().pathname}</div>;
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

function chord(code: string, o: KeyboardEventInit = {}, target: Element = document.body) {
  return fireEvent.keyDown(target, { key: code, code, altKey: true, ...o });
}

beforeEach(() => {
  m.admitted = true;
  m.isLoading = false;
  m.isError = false;
  m.terms = [
    term("a", { cwd: "/work/p", started_unix: 10 }),
    term("b", { cwd: "/work/p", started_unix: 20 }),
    term("c", { cwd: "/work/q", started_unix: 30 }),
    term("x", { cwd: "/work/p", pane_dead: true }),
  ];
});
afterEach(async () => {
  cleanup();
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

  it("a blocked sibling shows needs badge 1 with aria-label '1 need you'", () => {
    m.terms = [...m.terms, term("z", { blocked: true, cwd: "/work/q" })];
    mount();
    const badge = screen.getByTestId("kb-term-switcher-needs");
    expect(badge.textContent).toBe("1");
    expect(badge.getAttribute("aria-label")).toBe("1 need you");
    expect(badge.getAttribute("aria-hidden")).toBeNull();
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
    expect(groups.map((g) => g.textContent?.startsWith("This project"))).toEqual([true, false]);
    expect(screen.getAllByRole("option").map((o) => o.getAttribute("data-term"))).toEqual(["b", "a", "c"]);
    expect(list.getAttribute("aria-activedescendant")).toBeTruthy();
    const rowC = screen.getAllByRole("option").find((o) => o.getAttribute("data-term") === "c")!;
    const rowB = screen.getAllByRole("option").find((o) => o.getAttribute("data-term") === "b")!;
    expect(rowC.textContent).toContain("needs you");
    expect(rowB.textContent).toContain("finished");
    expect(rowC.getAttribute("data-mark")).toBe("asks");
    expect(rowB.getAttribute("data-mark")).toBe("finished");
    const rowA = screen.getAllByRole("option").find((o) => o.getAttribute("data-term") === "a")!;
    expect(rowA.getAttribute("aria-current")).toBe("true");
    expect(rowA.getAttribute("aria-selected")).toBe("true");
    expect(rowB.getAttribute("aria-selected")).toBe("false");
  });

  it("lists This project first, needs-you first inside each group", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "a" ? term("a", { cwd: "/work/p", started_unix: 10, blocked: true }) : t));
    mount("b");
    fireEvent.click(btn());
    const ids = screen.getAllByRole("option").map((o) => o.getAttribute("data-term"));
    expect(ids).toEqual(["a", "b", "c"]);
  });

  it("clicking a row navigates to /terminals/<id> and closes", () => {
    mount();
    fireEvent.click(btn());
    const rowC = screen.getAllByRole("option").find((o) => o.getAttribute("data-term") === "c")!;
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
    fireEvent.keyDown(list, { key: "ArrowDown" });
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

describe("TermSwitcher active row", () => {
  it("starts on the first needs row, not merely the first non-current row", () => {
    m.terms = [...m.terms, term("z", { blocked: true, cwd: "/work/q", started_unix: 5 })];
    mount("a");
    fireEvent.click(btn());
    const active = screen.getByRole("listbox").getAttribute("aria-activedescendant");
    expect(document.getElementById(active!)!.getAttribute("data-term")).toBe("z");
  });

  it("a live re-sort while open never moves Enter onto another terminal", () => {
    mount("a");
    fireEvent.click(btn());
    const list = screen.getByRole("listbox");
    const activeTerm = () => document.getElementById(list.getAttribute("aria-activedescendant")!)!.getAttribute("data-term");
    expect(activeTerm()).toBe("b");
    // c becomes blocked: it sorts ahead of b, shifting every index.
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
    mount("a"); // flat: c, b, a
    chord("ArrowDown");
    expect(where()).toBe("/terminals/c");
  });

  it("Alt+ArrowUp steps back", () => {
    mount("a");
    chord("ArrowUp");
    expect(where()).toBe("/terminals/b");
  });

  it("Alt+N goes to the next needs-you terminal", () => {
    m.terms = m.terms.map((t) => ((t as TermRow).id === "c" ? term("c", { cwd: "/work/q", blocked: true }) : t));
    mount("a");
    chord("KeyN");
    expect(where()).toBe("/terminals/c");
  });

  it("plain, Ctrl+Alt and Alt+Shift keys do not navigate", () => {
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
    expect(btn().getAttribute("aria-label")).toBeNull();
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
    expect(btn().getAttribute("aria-label")).toBe("Terminals");
    expect(btn().classList.contains("kb-term-switcher__btn--icon")).toBe(true);
    expect(btn().querySelector("svg")).not.toBeNull();
    expect(btn().textContent).not.toContain("Terminals");
    const count = screen.getByTestId("kb-term-switcher-count");
    expect(count.textContent).toBe("4");
    // The warn variant when any terminal needs you; the needs element keeps its id and label.
    expect(count.classList.contains("is-needs")).toBe(true);
    expect(screen.getByTestId("kb-term-switcher-needs").getAttribute("aria-label")).toBe("1 need you");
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
    const rows = screen.getAllByRole("option");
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
    expect(screen.getAllByRole("option").map((o) => o.getAttribute("data-term"))).toEqual(["c", "b", "a"]);
    const c = screen.getAllByRole("option")[0];
    expect(c.querySelector(".kb-attmark--asks")).not.toBeNull();
    expect(c.querySelector(".kb-term-switcher__shape")).toBeNull();
    // No other group repeats it.
    expect(screen.getAllByRole("option").length).toBe(3);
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
    fireEvent.click(screen.getAllByRole("option").find((o) => o.getAttribute("data-term") === "b")!);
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
    await waitFor(() => expect(where()).toBe("/terminals/c"));
    fireEvent.click(btn());
    chord("ArrowUp");
    await waitFor(() => expect(where()).toBe("/terminals/b"));
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });
});
